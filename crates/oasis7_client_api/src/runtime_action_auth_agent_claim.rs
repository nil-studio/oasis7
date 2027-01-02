use super::*;

pub const MAIN_TOKEN_AGENT_CLAIM_AUTH_SIGNATURE_V1_PREFIX: &str = "ocagentclaimauth:v1:";
pub const MAIN_TOKEN_AGENT_CLAIM_RELEASE_AUTH_SIGNATURE_V1_PREFIX: &str =
    "ocagentclaimreleaseauth:v1:";

#[derive(Debug, Clone, PartialEq, Serialize)]
pub(super) struct ClaimAgentSigningData<'a> {
    pub(super) claimer_agent_id: &'a str,
    pub(super) target_agent_id: &'a str,
    pub(super) owner_account_id: &'a str,
    #[serde(
        skip_serializing_if = "Option::is_none",
        with = "crate::chain_transfer_wire::decimal_u128_wire::option"
    )]
    pub(super) max_fee: Option<u128>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub(super) struct ReleaseAgentClaimSigningData<'a> {
    pub(super) claimer_agent_id: &'a str,
    pub(super) target_agent_id: &'a str,
    pub(super) owner_account_id: &'a str,
}

pub(super) fn validate_canonical_user_pk_account_id(
    account_id: &str,
) -> Result<&str, MainTokenActionAuthError> {
    let trimmed = account_id.trim();
    if trimmed != account_id {
        return Err(MainTokenActionAuthError::InvalidRequest(format!(
            "agent claim owner_account_id must not contain surrounding whitespace: {account_id}"
        )));
    }
    let Some(pubkey_hex) = account_id.strip_prefix("oc:pk:") else {
        return Err(MainTokenActionAuthError::AccountMismatch(format!(
            "agent claim owner_account_id must use canonical `oc:pk:<64-lowercase-hex>` format: {account_id}"
        )));
    };
    if pubkey_hex.len() != 64
        || !pubkey_hex
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(MainTokenActionAuthError::AccountMismatch(format!(
            "agent claim owner_account_id must contain 64 lowercase ASCII hex digits: {account_id}"
        )));
    }
    Ok(pubkey_hex)
}

pub(super) struct AgentClaimInlineFields<'a> {
    pub(super) claimer: &'a str,
    pub(super) target: &'a str,
    pub(super) owner_account_id: Option<&'a str>,
    pub(super) chain_id: Option<&'a str>,
    pub(super) nonce: Option<u64>,
    pub(super) public_key: Option<&'a str>,
    pub(super) signature: Option<&'a str>,
}

pub(super) fn agent_claim_inline_fields(
    action: &runtime::Action,
) -> Option<AgentClaimInlineFields<'_>> {
    match action {
        runtime::Action::ClaimAgent {
            claimer_agent_id,
            target_agent_id,
            owner_account_id,
            chain_id,
            nonce,
            public_key,
            signature,
            ..
        }
        | runtime::Action::ReleaseAgentClaim {
            claimer_agent_id,
            target_agent_id,
            owner_account_id,
            chain_id,
            nonce,
            public_key,
            signature,
        } => Some(AgentClaimInlineFields {
            claimer: claimer_agent_id.as_str(),
            target: target_agent_id.as_str(),
            owner_account_id: owner_account_id.as_deref(),
            chain_id: chain_id.as_deref(),
            nonce: *nonce,
            public_key: public_key.as_deref(),
            signature: signature.as_deref(),
        }),
        _ => None,
    }
}

pub(super) fn validate_agent_claim_inline_context(
    action: &runtime::Action,
    validated_chain_id: Option<&str>,
    controller_nonce: Option<u64>,
) -> Result<(), MainTokenActionAuthError> {
    let Some(AgentClaimInlineFields {
        claimer,
        target,
        owner_account_id: owner_opt,
        chain_id: act_chain_id,
        nonce: act_nonce,
        ..
    }) = agent_claim_inline_fields(action)
    else {
        return Ok(());
    };
    if claimer.trim().is_empty() {
        return Err(MainTokenActionAuthError::InvalidRequest(
            "agent claim claimer_agent_id cannot be empty".to_string(),
        ));
    }
    if target.trim().is_empty() {
        return Err(MainTokenActionAuthError::InvalidRequest(
            "agent claim target_agent_id cannot be empty".to_string(),
        ));
    }
    let owner = owner_opt.ok_or_else(|| {
        MainTokenActionAuthError::InvalidRequest(
            "agent claim owner_account_id is required".to_string(),
        )
    })?;
    validate_canonical_user_pk_account_id(owner)?;
    let expected_cid = validated_chain_id.ok_or_else(|| {
        MainTokenActionAuthError::InvalidRequest("agent claim chain_id is required".to_string())
    })?;
    if let Some(inline_cid) = act_chain_id {
        let normalized_cid = crate::signing::validate_signing_chain_id(Some(inline_cid))
            .map_err(|msg| MainTokenActionAuthError::InvalidRequest(msg.to_string()))?;
        if normalized_cid != expected_cid {
            return Err(MainTokenActionAuthError::InvalidRequest(format!(
                "agent claim inline chain_id mismatch: action={normalized_cid} proof={expected_cid}"
            )));
        }
    }
    let expected_nonce = controller_nonce.ok_or_else(|| {
        MainTokenActionAuthError::InvalidRequest("agent claim nonce is required".to_string())
    })?;
    if expected_nonce == 0 {
        return Err(MainTokenActionAuthError::InvalidRequest(
            "agent claim nonce must be > 0".to_string(),
        ));
    }
    if let Some(inline_nonce) = act_nonce
        && inline_nonce != expected_nonce
    {
        return Err(MainTokenActionAuthError::InvalidRequest(format!(
            "agent claim inline nonce mismatch: action={inline_nonce} proof={expected_nonce}"
        )));
    }
    Ok(())
}

pub(super) fn validate_agent_claim_account_and_inline_proof(
    action: &runtime::Action,
    account_id: &str,
    public_key: Option<&str>,
    proof_signature: Option<&str>,
) -> Result<(), MainTokenActionAuthError> {
    let Some(AgentClaimInlineFields {
        owner_account_id: owner_opt,
        public_key: inline_pk,
        signature: inline_sig,
        ..
    }) = agent_claim_inline_fields(action)
    else {
        return Ok(());
    };
    let owner = owner_opt.ok_or_else(|| {
        MainTokenActionAuthError::InvalidRequest(
            "agent claim owner_account_id is required".to_string(),
        )
    })?;
    validate_canonical_user_pk_account_id(owner)?;
    if account_id != owner {
        return Err(MainTokenActionAuthError::AccountMismatch(format!(
            "main token auth account_id does not match agent claim owner_account_id: expected={owner} actual={account_id}"
        )));
    }
    let public_key = public_key.ok_or_else(|| {
        MainTokenActionAuthError::InvalidRequest(
            "main token auth public key is required for agent claim owner binding".to_string(),
        )
    })?;
    let expected_account = main_token_account_id_from_node_public_key(public_key);
    if account_id != expected_account {
        return Err(MainTokenActionAuthError::AccountMismatch(format!(
            "main token auth account_id does not match signer public key: expected={expected_account} actual={account_id}"
        )));
    }
    if let Some(act_pk) = inline_pk {
        let normalized_act_pk =
            normalize_public_key_field(act_pk, "agent claim inline public_key")?;
        if normalized_act_pk != public_key {
            return Err(MainTokenActionAuthError::AccountMismatch(format!(
                "agent claim inline public_key mismatch: action={normalized_act_pk} proof={public_key}"
            )));
        }
    }
    if let (Some(act_sig), Some(proof_sig)) = (inline_sig, proof_signature)
        && act_sig != proof_sig
    {
        return Err(MainTokenActionAuthError::InvalidSignature(
            "agent claim inline signature does not match auth proof signature".to_string(),
        ));
    }
    Ok(())
}

pub fn sign_claim_agent_action(
    claimer_agent_id: &str,
    target_agent_id: &str,
    owner_account_id: &str,
    chain_id: &str,
    nonce: u64,
    signer_public_key_hex: &str,
    signer_private_key_hex: &str,
) -> Result<(runtime::Action, MainTokenActionAuthProof), MainTokenActionAuthError> {
    sign_claim_agent_action_with_max_fee(
        claimer_agent_id,
        target_agent_id,
        owner_account_id,
        chain_id,
        nonce,
        None,
        signer_public_key_hex,
        signer_private_key_hex,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn sign_claim_agent_action_with_max_fee(
    claimer_agent_id: &str,
    target_agent_id: &str,
    owner_account_id: &str,
    chain_id: &str,
    nonce: u64,
    max_fee: Option<u128>,
    signer_public_key_hex: &str,
    signer_private_key_hex: &str,
) -> Result<(runtime::Action, MainTokenActionAuthProof), MainTokenActionAuthError> {
    sign_claim_agent_action_with_max_fee_and_attestation(
        claimer_agent_id,
        target_agent_id,
        owner_account_id,
        chain_id,
        nonce,
        max_fee,
        None,
        signer_public_key_hex,
        signer_private_key_hex,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn sign_claim_agent_action_with_max_fee_and_attestation(
    claimer_agent_id: &str,
    target_agent_id: &str,
    owner_account_id: &str,
    chain_id: &str,
    nonce: u64,
    max_fee: Option<u128>,
    sybil_attestation: Option<oasis7_agent_api::world_action::StarterSybilAttestationV1>,
    signer_public_key_hex: &str,
    signer_private_key_hex: &str,
) -> Result<(runtime::Action, MainTokenActionAuthProof), MainTokenActionAuthError> {
    validate_canonical_user_pk_account_id(owner_account_id)?;
    let validated_chain_id = crate::signing::validate_signing_chain_id(Some(chain_id))
        .map_err(|msg| MainTokenActionAuthError::InvalidRequest(msg.to_string()))?;
    let mut action = runtime::Action::ClaimAgent {
        claimer_agent_id: claimer_agent_id.to_string(),
        target_agent_id: target_agent_id.to_string(),
        owner_account_id: Some(owner_account_id.to_string()),
        chain_id: Some(validated_chain_id.to_string()),
        nonce: Some(nonce),
        public_key: None,
        signature: None,
        max_fee,
        sybil_attestation,
    };
    let proof = sign_main_token_runtime_action_auth_with_context(
        &action,
        owner_account_id,
        validated_chain_id,
        Some(nonce),
        signer_public_key_hex,
        signer_private_key_hex,
    )?;
    if let runtime::Action::ClaimAgent {
        public_key,
        signature,
        ..
    } = &mut action
    {
        *public_key = proof.public_key.clone();
        *signature = proof.signature.clone();
    }
    Ok((action, proof))
}

pub fn sign_release_agent_claim_action(
    claimer_agent_id: &str,
    target_agent_id: &str,
    owner_account_id: &str,
    chain_id: &str,
    nonce: u64,
    signer_public_key_hex: &str,
    signer_private_key_hex: &str,
) -> Result<(runtime::Action, MainTokenActionAuthProof), MainTokenActionAuthError> {
    validate_canonical_user_pk_account_id(owner_account_id)?;
    let validated_chain_id = crate::signing::validate_signing_chain_id(Some(chain_id))
        .map_err(|msg| MainTokenActionAuthError::InvalidRequest(msg.to_string()))?;
    let mut action = runtime::Action::ReleaseAgentClaim {
        claimer_agent_id: claimer_agent_id.to_string(),
        target_agent_id: target_agent_id.to_string(),
        owner_account_id: Some(owner_account_id.to_string()),
        chain_id: Some(validated_chain_id.to_string()),
        nonce: Some(nonce),
        public_key: None,
        signature: None,
    };
    let proof = sign_main_token_runtime_action_auth_with_context(
        &action,
        owner_account_id,
        validated_chain_id,
        Some(nonce),
        signer_public_key_hex,
        signer_private_key_hex,
    )?;
    if let runtime::Action::ReleaseAgentClaim {
        public_key,
        signature,
        ..
    } = &mut action
    {
        *public_key = proof.public_key.clone();
        *signature = proof.signature.clone();
    }
    Ok((action, proof))
}

pub fn extract_inline_agent_claim_auth_proof(
    action: &runtime::Action,
) -> Result<Option<MainTokenActionAuthProof>, MainTokenActionAuthError> {
    let Some(AgentClaimInlineFields {
        owner_account_id: owner_opt,
        chain_id: chain_opt,
        nonce: nonce_opt,
        public_key: pk_opt,
        signature: sig_opt,
        ..
    }) = agent_claim_inline_fields(action)
    else {
        return Ok(None);
    };
    let account_id = owner_opt
        .ok_or_else(|| {
            MainTokenActionAuthError::InvalidRequest(
                "agent claim owner_account_id is required".to_string(),
            )
        })?
        .to_string();
    let chain_id = Some(
        chain_opt
            .ok_or_else(|| {
                MainTokenActionAuthError::InvalidRequest(
                    "agent claim chain_id is required".to_string(),
                )
            })?
            .to_string(),
    );
    let controller_nonce = Some(nonce_opt.ok_or_else(|| {
        MainTokenActionAuthError::InvalidRequest("agent claim nonce is required".to_string())
    })?);
    let public_key = Some(
        pk_opt
            .ok_or_else(|| {
                MainTokenActionAuthError::InvalidRequest(
                    "agent claim public_key is required".to_string(),
                )
            })?
            .to_string(),
    );
    let signature = Some(
        sig_opt
            .ok_or_else(|| {
                MainTokenActionAuthError::InvalidRequest(
                    "agent claim signature is required".to_string(),
                )
            })?
            .to_string(),
    );
    Ok(Some(MainTokenActionAuthProof {
        scheme: MainTokenActionAuthScheme::Ed25519,
        account_id,
        chain_id,
        controller_nonce,
        public_key,
        signature,
        threshold: None,
        participant_signatures: Vec::new(),
    }))
}
