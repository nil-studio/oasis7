//! Typed runtime action signing shared by WorldService and Node.
//! The signature domains and JSON bytes are unchanged; controller policy is caller-owned.
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use oasis7_agent_api::world_action as runtime;
use serde::Serialize;

use crate::{
    MainTokenActionAuthProof, MainTokenActionAuthScheme, MainTokenActionParticipantSignature,
    VerifiedMainTokenActionAuth,
    signing::{
        MainTokenTransferSigningData, build_transfer_signing_payload_borrowed,
        sign_transfer_borrowed, verify_transfer_borrowed_with_image,
    },
};

const MAIN_TOKEN_ACTION_AUTH_PAYLOAD_VERSION: u8 = 1;
const MAIN_TOKEN_CLAIM_AUTH_SIGNATURE_V1_PREFIX: &str = "occlaimauth:v1:";
const MAIN_TOKEN_GENESIS_AUTH_SIGNATURE_V1_PREFIX: &str = "ocgenesisauth:v1:";
const MAIN_TOKEN_TREASURY_AUTH_SIGNATURE_V1_PREFIX: &str = "octreasuryauth:v1:";
const MAIN_TOKEN_TREASURY_FUND_AUTH_SIGNATURE_V1_PREFIX: &str = "octreasuryfundauth:v1:";
const MAIN_TOKEN_RESTRICTED_CLAIM_LIVEOPS_POOL_TOP_UP_AUTH_SIGNATURE_V1_PREFIX: &str =
    "ocrestrictedclaimliveopspoolauth:v1:";
const MAIN_TOKEN_RESTRICTED_GRANT_ADMIN_REGISTRY_AUTH_SIGNATURE_V1_PREFIX: &str =
    "ocrestrictedgrantadminauth:v1:";
#[path = "runtime_action_auth_agent_claim.rs"]
mod agent_claim;
use agent_claim::{
    AgentClaimInlineFields, ClaimAgentSigningData, ReleaseAgentClaimSigningData,
    agent_claim_inline_fields, validate_agent_claim_account_and_inline_proof,
    validate_agent_claim_inline_context,
};
pub use agent_claim::{
    MAIN_TOKEN_AGENT_CLAIM_AUTH_SIGNATURE_V1_PREFIX,
    MAIN_TOKEN_AGENT_CLAIM_RELEASE_AUTH_SIGNATURE_V1_PREFIX, extract_inline_agent_claim_auth_proof,
    sign_claim_agent_action, sign_release_agent_claim_action,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MainTokenActionAuthError {
    InvalidRequest(String),
    InvalidSignature(String),
    AccountMismatch(String),
    UnsupportedAction(String),
}

impl std::fmt::Display for MainTokenActionAuthError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidRequest(message)
            | Self::InvalidSignature(message)
            | Self::AccountMismatch(message)
            | Self::UnsupportedAction(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for MainTokenActionAuthError {}

#[derive(Debug, Clone, PartialEq, Serialize)]
struct MainTokenActionSigningEnvelope<'a> {
    version: u8,
    operation: &'static str,
    account_id: &'a str,
    public_key: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    chain_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    controller_nonce: Option<u64>,
    action: MainTokenActionSigningPayload<'a>,
}

pub fn main_token_controller_nonce_required(action: &runtime::Action) -> bool {
    matches!(
        action,
        runtime::Action::InitializeMainTokenGenesis { .. }
            | runtime::Action::DistributeMainTokenTreasury { .. }
            | runtime::Action::TopUpRestrictedStarterClaimLiveopsPool { .. }
            | runtime::Action::UpdateRestrictedStarterClaimAdminRegistry { .. }
            | runtime::Action::ClaimAgent { .. }
            | runtime::Action::ReleaseAgentClaim { .. }
    )
}

fn validate_action_auth_context<'a>(
    action: &runtime::Action,
    chain_id: Option<&'a str>,
    controller_nonce: Option<u64>,
    require_chain_context: bool,
) -> Result<Option<&'a str>, MainTokenActionAuthError> {
    let require_chain_context = require_chain_context
        || matches!(
            action,
            runtime::Action::ClaimAgent { .. } | runtime::Action::ReleaseAgentClaim { .. }
        );
    let validated_chain_id = if require_chain_context || chain_id.is_some() {
        Some(
            crate::signing::validate_signing_chain_id(chain_id)
                .map_err(|msg| MainTokenActionAuthError::InvalidRequest(msg.to_string()))?,
        )
    } else {
        None
    };
    if matches!(action, runtime::Action::TransferMainToken { .. }) {
        if controller_nonce.is_some() {
            return Err(MainTokenActionAuthError::InvalidRequest(
                "main token transfer proof cannot carry controller_nonce".to_string(),
            ));
        }
    } else if main_token_controller_nonce_required(action) {
        match controller_nonce {
            Some(0) => {
                return Err(MainTokenActionAuthError::InvalidRequest(
                    "main token auth controller_nonce must be > 0".to_string(),
                ));
            }
            None if require_chain_context => {
                return Err(MainTokenActionAuthError::InvalidRequest(
                    "main token auth controller_nonce is required for controller actions"
                        .to_string(),
                ));
            }
            _ => {}
        }
    } else if controller_nonce.is_some() {
        return Err(MainTokenActionAuthError::InvalidRequest(
            "main token auth controller_nonce is only valid for controller actions".to_string(),
        ));
    }
    validate_agent_claim_inline_context(action, validated_chain_id, controller_nonce)?;
    Ok(validated_chain_id)
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", content = "data")]
enum MainTokenActionSigningPayload<'a> {
    ClaimMainTokenVesting(ClaimMainTokenVestingSigningData<'a>),
    InitializeMainTokenGenesis(InitializeMainTokenGenesisSigningData<'a>),
    DistributeMainTokenTreasury(DistributeMainTokenTreasurySigningData<'a>),
    TopUpRestrictedStarterClaimLiveopsPool(TopUpRestrictedStarterClaimLiveopsPoolSigningData<'a>),
    UpdateRestrictedStarterClaimAdminRegistry(
        UpdateRestrictedStarterClaimAdminRegistrySigningData<'a>,
    ),
    FundMainTokenTreasury(FundMainTokenTreasurySigningData<'a>),
    ClaimAgent(ClaimAgentSigningData<'a>),
    ReleaseAgentClaim(ReleaseAgentClaimSigningData<'a>),
}

#[derive(Debug, Clone, PartialEq, Serialize)]
struct ClaimMainTokenVestingSigningData<'a> {
    bucket_id: &'a str,
    beneficiary: &'a str,
    nonce: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
struct InitializeMainTokenGenesisSigningData<'a> {
    allocations: &'a [runtime::MainTokenGenesisAllocationPlan],
}

#[derive(Debug, Clone, PartialEq, Serialize)]
struct DistributeMainTokenTreasurySigningData<'a> {
    proposal_id: u64,
    distribution_id: &'a str,
    bucket_id: &'a str,
    distributions: &'a [runtime::MainTokenTreasuryDistribution],
}

#[derive(Debug, Clone, PartialEq, Serialize)]
struct TopUpRestrictedStarterClaimLiveopsPoolSigningData<'a> {
    controller_account_id: &'a str,
    top_up_id: &'a str,
    #[serde(with = "crate::chain_transfer_wire::decimal_u128_wire")]
    amount: u128,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
struct UpdateRestrictedStarterClaimAdminRegistrySigningData<'a> {
    controller_account_id: &'a str,
    next_admin_account_ids: &'a [String],
}

#[derive(Debug, Clone, PartialEq, Serialize)]
struct FundMainTokenTreasurySigningData<'a> {
    funding_id: &'a str,
    funder_account_id: &'a str,
    target_bucket_id: &'a str,
    #[serde(with = "crate::chain_transfer_wire::decimal_u128_wire")]
    amount: u128,
    nonce: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    memo: Option<&'a str>,
}

pub use oasis7_agent_api::world_action::main_token_action_auth_required;

fn map_client_signing_error(error: crate::ClientSigningError) -> MainTokenActionAuthError {
    match error {
        crate::ClientSigningError::InvalidRequest(message) => {
            MainTokenActionAuthError::InvalidRequest(message)
        }
        crate::ClientSigningError::InvalidSignature(message) => {
            MainTokenActionAuthError::InvalidSignature(message)
        }
        crate::ClientSigningError::AccountMismatch(message) => {
            MainTokenActionAuthError::AccountMismatch(message)
        }
    }
}

impl From<crate::ClientSigningError> for MainTokenActionAuthError {
    fn from(error: crate::ClientSigningError) -> Self {
        map_client_signing_error(error)
    }
}

// Same canonical account derivation used by WorldState. Inputs here are
// the normalized or signing-time public key text, not an authority grant.
fn main_token_account_id_from_node_public_key(public_key_hex: &str) -> String {
    format!("oc:pk:{}", public_key_hex.trim().to_ascii_lowercase())
}

pub fn sign_main_token_runtime_action_auth(
    action: &runtime::Action,
    account_id: &str,
    signer_public_key_hex: &str,
    signer_private_key_hex: &str,
) -> Result<MainTokenActionAuthProof, MainTokenActionAuthError> {
    sign_main_token_runtime_action_auth_inner(
        action,
        account_id,
        None,
        None,
        false,
        signer_public_key_hex,
        signer_private_key_hex,
    )
}

pub fn sign_main_token_runtime_action_auth_with_context(
    action: &runtime::Action,
    account_id: &str,
    chain_id: &str,
    controller_nonce: Option<u64>,
    signer_public_key_hex: &str,
    signer_private_key_hex: &str,
) -> Result<MainTokenActionAuthProof, MainTokenActionAuthError> {
    sign_main_token_runtime_action_auth_inner(
        action,
        account_id,
        Some(chain_id),
        controller_nonce,
        true,
        signer_public_key_hex,
        signer_private_key_hex,
    )
}

fn sign_main_token_runtime_action_auth_inner(
    action: &runtime::Action,
    account_id: &str,
    chain_id: Option<&str>,
    controller_nonce: Option<u64>,
    require_chain_context: bool,
    signer_public_key_hex: &str,
    signer_private_key_hex: &str,
) -> Result<MainTokenActionAuthProof, MainTokenActionAuthError> {
    ensure_main_token_action_supported(action)?;
    let validated_chain_id =
        validate_action_auth_context(action, chain_id, controller_nonce, require_chain_context)?;
    if let Some(transfer) = MainTokenTransferSigningData::from_runtime_action(action) {
        if let Some(expected_chain_id) = validated_chain_id {
            let actual = crate::signing::validate_signing_chain_id(transfer.chain_id)
                .map_err(|msg| MainTokenActionAuthError::InvalidRequest(msg.to_string()))?;
            if actual != expected_chain_id {
                return Err(MainTokenActionAuthError::InvalidRequest(
                    "main token transfer chain_id does not match signing context chain_id"
                        .to_string(),
                ));
            }
        }
        return sign_transfer_borrowed(
            transfer,
            account_id,
            signer_public_key_hex,
            signer_private_key_hex,
        )
        .map_err(map_client_signing_error);
    }
    let account_id = normalize_required_field(account_id, "main token auth account_id")?;
    let public_key =
        normalize_public_key_field(signer_public_key_hex, "main token auth signer public key")?;
    let signing_key =
        signing_key_from_hex(signer_private_key_hex, "main token auth signer private key")?;
    verify_keypair_match(
        &signing_key,
        public_key.as_str(),
        "main token auth signer public key",
    )?;
    validate_main_token_action_account_binding(
        action,
        account_id.as_str(),
        Some(public_key.as_str()),
    )?;
    let payload = build_main_token_action_signing_payload_with_context(
        action,
        account_id.as_str(),
        public_key.as_str(),
        validated_chain_id,
        controller_nonce,
    )?;
    let signature: Signature = signing_key.sign(payload.as_slice());
    Ok(MainTokenActionAuthProof {
        scheme: MainTokenActionAuthScheme::Ed25519,
        account_id,
        chain_id: validated_chain_id.map(ToOwned::to_owned),
        controller_nonce,
        public_key: Some(public_key),
        signature: Some(format!(
            "{}{}",
            main_token_action_signature_prefix(action)?,
            hex::encode(signature.to_bytes())
        )),
        threshold: None,
        participant_signatures: Vec::new(),
    })
}

pub fn sign_threshold_main_token_runtime_action_auth(
    action: &runtime::Action,
    account_id: &str,
    threshold: u16,
    signer_keypairs: &[(&str, &str)],
) -> Result<MainTokenActionAuthProof, MainTokenActionAuthError> {
    sign_threshold_main_token_runtime_action_auth_inner(
        action,
        account_id,
        None,
        None,
        false,
        threshold,
        signer_keypairs,
    )
}

pub fn sign_threshold_main_token_runtime_action_auth_with_context(
    action: &runtime::Action,
    account_id: &str,
    chain_id: &str,
    controller_nonce: Option<u64>,
    threshold: u16,
    signer_keypairs: &[(&str, &str)],
) -> Result<MainTokenActionAuthProof, MainTokenActionAuthError> {
    sign_threshold_main_token_runtime_action_auth_inner(
        action,
        account_id,
        Some(chain_id),
        controller_nonce,
        true,
        threshold,
        signer_keypairs,
    )
}

fn sign_threshold_main_token_runtime_action_auth_inner(
    action: &runtime::Action,
    account_id: &str,
    chain_id: Option<&str>,
    controller_nonce: Option<u64>,
    require_chain_context: bool,
    threshold: u16,
    signer_keypairs: &[(&str, &str)],
) -> Result<MainTokenActionAuthProof, MainTokenActionAuthError> {
    ensure_main_token_action_supported(action)?;
    if matches!(
        action,
        runtime::Action::TransferMainToken { .. }
            | runtime::Action::ClaimAgent { .. }
            | runtime::Action::ReleaseAgentClaim { .. }
    ) {
        return Err(MainTokenActionAuthError::InvalidRequest(
            "action requires single-owner ed25519 proof and does not support threshold_ed25519"
                .to_string(),
        ));
    }
    let validated_chain_id =
        validate_action_auth_context(action, chain_id, controller_nonce, require_chain_context)?;
    if threshold == 0 {
        return Err(MainTokenActionAuthError::InvalidRequest(
            "main token auth threshold must be > 0".to_string(),
        ));
    }
    let account_id = normalize_required_field(account_id, "main token auth account_id")?;
    if signer_keypairs.len() < threshold as usize {
        return Err(MainTokenActionAuthError::InvalidRequest(format!(
            "main token auth participant count below threshold: participants={} threshold={threshold}",
            signer_keypairs.len()
        )));
    }
    let mut participant_signatures = Vec::with_capacity(signer_keypairs.len());
    for (public_key_hex, private_key_hex) in signer_keypairs {
        let public_key =
            normalize_public_key_field(public_key_hex, "main token auth signer public key")?;
        let signing_key =
            signing_key_from_hex(private_key_hex, "main token auth signer private key")?;
        verify_keypair_match(
            &signing_key,
            public_key.as_str(),
            "main token auth signer public key",
        )?;
        let payload = build_main_token_action_signing_payload_with_context(
            action,
            account_id.as_str(),
            public_key.as_str(),
            validated_chain_id,
            controller_nonce,
        )?;
        let signature: Signature = signing_key.sign(payload.as_slice());
        participant_signatures.push(MainTokenActionParticipantSignature {
            public_key,
            signature: format!(
                "{}{}",
                main_token_action_signature_prefix(action)?,
                hex::encode(signature.to_bytes())
            ),
        });
    }
    Ok(MainTokenActionAuthProof {
        scheme: MainTokenActionAuthScheme::ThresholdEd25519,
        account_id,
        chain_id: validated_chain_id.map(ToOwned::to_owned),
        controller_nonce,
        public_key: None,
        signature: None,
        threshold: Some(threshold),
        participant_signatures,
    })
}

pub fn verify_main_token_runtime_action_auth(
    action: &runtime::Action,
    proof: &MainTokenActionAuthProof,
) -> Result<VerifiedMainTokenActionAuth, MainTokenActionAuthError> {
    verify_main_token_runtime_action_auth_with(
        action,
        proof,
        None,
        &mut |account, key| {
            build_main_token_action_signing_payload_with_context(
                action,
                account,
                key,
                proof.chain_id.as_deref(),
                proof.controller_nonce,
            )
        },
        &mut |_| Ok(()),
    )
}

pub fn verify_main_token_runtime_action_auth_for_chain(
    action: &runtime::Action,
    proof: &MainTokenActionAuthProof,
    expected_chain_id: &str,
) -> Result<VerifiedMainTokenActionAuth, MainTokenActionAuthError> {
    verify_main_token_runtime_action_auth_with(
        action,
        proof,
        Some(expected_chain_id),
        &mut |account, key| {
            build_main_token_action_signing_payload_with_context(
                action,
                account,
                key,
                proof.chain_id.as_deref(),
                proof.controller_nonce,
            )
        },
        &mut |_| Ok(()),
    )
}

fn verify_main_token_runtime_action_auth_with<E, P: AsRef<[u8]>>(
    action: &runtime::Action,
    proof: &MainTokenActionAuthProof,
    expected_chain_id: Option<&str>,
    image: &mut impl FnMut(&str, &str) -> Result<P, E>,
    before_curve: &mut impl FnMut(usize) -> Result<(), E>,
) -> Result<VerifiedMainTokenActionAuth, E>
where
    E: From<MainTokenActionAuthError> + From<crate::ClientSigningError>,
{
    ensure_main_token_action_supported(action)?;
    let expected_chain_id = match expected_chain_id {
        Some(expected) => Some(
            crate::signing::validate_signing_chain_id(Some(expected))
                .map_err(|msg| MainTokenActionAuthError::InvalidRequest(msg.to_string()))?,
        ),
        None => None,
    };
    if let Some(transfer) = MainTokenTransferSigningData::from_runtime_action(action) {
        if proof.scheme != MainTokenActionAuthScheme::Ed25519 {
            return Err(MainTokenActionAuthError::InvalidRequest(
                "main token transfer verification requires ed25519 proof".to_string(),
            )
            .into());
        }
        if let Some(expected) = expected_chain_id {
            let actual = crate::signing::validate_signing_chain_id(transfer.chain_id)
                .map_err(|msg| MainTokenActionAuthError::InvalidRequest(msg.to_string()))?;
            if actual != expected {
                return Err(MainTokenActionAuthError::InvalidRequest(
                    "main token transfer chain_id does not match expected chain_id".to_string(),
                )
                .into());
            }
        }
        return verify_transfer_borrowed_with_image(
            transfer,
            proof,
            |_, account, key| image(account, key),
            before_curve,
        );
    }
    let validated_proof_chain_id = validate_action_auth_context(
        action,
        proof.chain_id.as_deref(),
        proof.controller_nonce,
        expected_chain_id.is_some(),
    )?;
    if let Some(expected) = expected_chain_id
        && validated_proof_chain_id != Some(expected)
    {
        return Err(MainTokenActionAuthError::InvalidRequest(
            "main token auth chain_id does not match expected chain_id".to_string(),
        )
        .into());
    }
    let account_id =
        normalize_required_field(proof.account_id.as_str(), "main token auth account_id")?;
    match proof.scheme {
        MainTokenActionAuthScheme::Ed25519 => {
            let public_key = normalize_public_key_field(
                proof.public_key.as_deref().ok_or_else(|| {
                    MainTokenActionAuthError::InvalidRequest(
                        "main token auth public_key is required for ed25519".to_string(),
                    )
                })?,
                "main token auth public key",
            )?;
            let payload = image(account_id.as_str(), public_key.as_str())?;
            validate_main_token_action_account_binding(
                action,
                account_id.as_str(),
                Some(public_key.as_str()),
            )?;
            validate_agent_claim_account_and_inline_proof(
                action,
                account_id.as_str(),
                Some(public_key.as_str()),
                proof.signature.as_deref(),
            )?;
            before_curve(payload.as_ref().len())?;
            verify_main_token_action_signature(
                action,
                public_key.as_str(),
                proof.signature.as_deref().ok_or_else(|| {
                    MainTokenActionAuthError::InvalidRequest(
                        "main token auth signature is required for ed25519".to_string(),
                    )
                })?,
                payload.as_ref(),
            )?;
            Ok(VerifiedMainTokenActionAuth {
                account_id,
                signer_public_keys: vec![public_key],
            })
        }
        MainTokenActionAuthScheme::ThresholdEd25519 => {
            if matches!(
                action,
                runtime::Action::ClaimAgent { .. } | runtime::Action::ReleaseAgentClaim { .. }
            ) {
                return Err(MainTokenActionAuthError::InvalidRequest(
                    "agent claim owner auth requires ed25519 proof".to_string(),
                )
                .into());
            }
            let threshold = proof.threshold.ok_or_else(|| {
                MainTokenActionAuthError::InvalidRequest(
                    "main token auth threshold is required for threshold_ed25519".to_string(),
                )
            })?;
            if threshold == 0 {
                return Err(MainTokenActionAuthError::InvalidRequest(
                    "main token auth threshold must be > 0".to_string(),
                )
                .into());
            }
            validate_main_token_action_account_binding(action, account_id.as_str(), None)?;
            if proof.participant_signatures.len() < threshold as usize {
                return Err(MainTokenActionAuthError::InvalidRequest(format!(
                    "main token auth participant count below threshold: participants={} threshold={threshold}",
                    proof.participant_signatures.len()
                )).into());
            }
            let mut signer_public_keys = Vec::with_capacity(proof.participant_signatures.len());
            let mut seen = std::collections::BTreeSet::new();
            for participant in &proof.participant_signatures {
                let public_key = normalize_public_key_field(
                    participant.public_key.as_str(),
                    "main token auth participant public key",
                )?;
                if !seen.insert(public_key.clone()) {
                    return Err(MainTokenActionAuthError::InvalidRequest(format!(
                        "duplicate main token auth participant public key: {public_key}"
                    ))
                    .into());
                }
                let payload = image(account_id.as_str(), public_key.as_str())?;
                before_curve(payload.as_ref().len())?;
                verify_main_token_action_signature(
                    action,
                    public_key.as_str(),
                    participant.signature.as_str(),
                    payload.as_ref(),
                )?;
                signer_public_keys.push(public_key);
            }
            Ok(VerifiedMainTokenActionAuth {
                account_id,
                signer_public_keys,
            })
        }
    }
}

#[cfg(test)]
fn build_main_token_action_signing_payload(
    action: &runtime::Action,
    account_id: &str,
    public_key: &str,
) -> Result<Vec<u8>, MainTokenActionAuthError> {
    build_main_token_action_signing_payload_with_context(action, account_id, public_key, None, None)
}

fn build_main_token_action_signing_payload_with_context(
    action: &runtime::Action,
    account_id: &str,
    public_key: &str,
    chain_id: Option<&str>,
    controller_nonce: Option<u64>,
) -> Result<Vec<u8>, MainTokenActionAuthError> {
    if let Some(transfer) = MainTokenTransferSigningData::from_runtime_action(action) {
        return build_transfer_signing_payload_borrowed(transfer, account_id, public_key)
            .map_err(map_client_signing_error);
    }
    let envelope = main_token_signing_envelope_with_context(
        action,
        account_id,
        public_key,
        chain_id,
        controller_nonce,
    )?;
    serde_json::to_vec(&envelope).map_err(|err| {
        MainTokenActionAuthError::InvalidRequest(format!(
            "encode main token auth signing payload failed: {err}"
        ))
    })
}

fn main_token_signing_envelope_with_context<'a>(
    action: &'a runtime::Action,
    account_id: &'a str,
    public_key: &'a str,
    chain_id: Option<&'a str>,
    controller_nonce: Option<u64>,
) -> Result<MainTokenActionSigningEnvelope<'a>, MainTokenActionAuthError> {
    Ok(MainTokenActionSigningEnvelope {
        version: MAIN_TOKEN_ACTION_AUTH_PAYLOAD_VERSION,
        operation: main_token_action_operation(action)?,
        account_id,
        public_key,
        chain_id,
        controller_nonce,
        action: build_main_token_action_signing_action(action)?,
    })
}

// Dark #8337: paid signing DATA image; verifier and Node integration follow.
#[path = "runtime_action_auth_paid_image.rs"]
mod paid_image;
pub use paid_image::{
    PaidMainTokenSigningImageV1, build_paid_main_token_signing_image_v1,
    build_paid_main_token_signing_image_with_context_v1,
};

// Dark #8337: same proof verifier with admitted scratch and paid JSON.
#[path = "runtime_action_auth_paid_verify.rs"]
mod paid_verify;
pub use paid_verify::{
    PaidMainTokenAuthErrorV1, PaidMainTokenAuthRefusalV1, PaidVerifiedMainTokenActionAuthV1,
    verify_main_token_runtime_action_auth_for_chain_with_work_v1,
    verify_main_token_runtime_action_auth_with_work_v1,
};

fn build_main_token_action_signing_action(
    action: &runtime::Action,
) -> Result<MainTokenActionSigningPayload<'_>, MainTokenActionAuthError> {
    match action {
        runtime::Action::ClaimMainTokenVesting {
            bucket_id,
            beneficiary,
            nonce,
        } => Ok(MainTokenActionSigningPayload::ClaimMainTokenVesting(
            ClaimMainTokenVestingSigningData {
                bucket_id: bucket_id.as_str(),
                beneficiary: beneficiary.as_str(),
                nonce: *nonce,
            },
        )),
        runtime::Action::InitializeMainTokenGenesis { allocations } => {
            Ok(MainTokenActionSigningPayload::InitializeMainTokenGenesis(
                InitializeMainTokenGenesisSigningData {
                    allocations: allocations.as_slice(),
                },
            ))
        }
        runtime::Action::DistributeMainTokenTreasury {
            proposal_id,
            distribution_id,
            bucket_id,
            distributions,
        } => Ok(MainTokenActionSigningPayload::DistributeMainTokenTreasury(
            DistributeMainTokenTreasurySigningData {
                proposal_id: *proposal_id,
                distribution_id: distribution_id.as_str(),
                bucket_id: bucket_id.as_str(),
                distributions: distributions.as_slice(),
            },
        )),
        runtime::Action::TopUpRestrictedStarterClaimLiveopsPool {
            controller_account_id,
            top_up_id,
            amount,
        } => Ok(
            MainTokenActionSigningPayload::TopUpRestrictedStarterClaimLiveopsPool(
                TopUpRestrictedStarterClaimLiveopsPoolSigningData {
                    controller_account_id: controller_account_id.as_str(),
                    top_up_id: top_up_id.as_str(),
                    amount: *amount,
                },
            ),
        ),
        runtime::Action::UpdateRestrictedStarterClaimAdminRegistry {
            controller_account_id,
            next_admin_account_ids,
        } => Ok(
            MainTokenActionSigningPayload::UpdateRestrictedStarterClaimAdminRegistry(
                UpdateRestrictedStarterClaimAdminRegistrySigningData {
                    controller_account_id: controller_account_id.as_str(),
                    next_admin_account_ids: next_admin_account_ids.as_slice(),
                },
            ),
        ),
        runtime::Action::FundMainTokenTreasury {
            funding_id,
            funder_account_id,
            target_bucket_id,
            amount,
            nonce,
            memo,
        } => Ok(MainTokenActionSigningPayload::FundMainTokenTreasury(
            FundMainTokenTreasurySigningData {
                funding_id: funding_id.as_str(),
                funder_account_id: funder_account_id.as_str(),
                target_bucket_id: target_bucket_id.as_str(),
                amount: *amount,
                nonce: *nonce,
                memo: memo.as_deref(),
            },
        )),
        runtime::Action::ClaimAgent {
            claimer_agent_id,
            target_agent_id,
            owner_account_id,
            ..
        } => {
            let owner = owner_account_id.as_deref().ok_or_else(|| {
                MainTokenActionAuthError::InvalidRequest(
                    "agent claim owner_account_id is required".to_string(),
                )
            })?;
            Ok(MainTokenActionSigningPayload::ClaimAgent(
                ClaimAgentSigningData {
                    claimer_agent_id: claimer_agent_id.as_str(),
                    target_agent_id: target_agent_id.as_str(),
                    owner_account_id: owner,
                },
            ))
        }
        runtime::Action::ReleaseAgentClaim {
            claimer_agent_id,
            target_agent_id,
            owner_account_id,
            ..
        } => {
            let owner = owner_account_id.as_deref().ok_or_else(|| {
                MainTokenActionAuthError::InvalidRequest(
                    "agent claim owner_account_id is required".to_string(),
                )
            })?;
            Ok(MainTokenActionSigningPayload::ReleaseAgentClaim(
                ReleaseAgentClaimSigningData {
                    claimer_agent_id: claimer_agent_id.as_str(),
                    target_agent_id: target_agent_id.as_str(),
                    owner_account_id: owner,
                },
            ))
        }
        _ => Err(MainTokenActionAuthError::UnsupportedAction(format!(
            "main token auth is not supported for action {action:?}"
        ))),
    }
}

fn validate_main_token_action_account_binding(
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

fn verify_main_token_action_signature(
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

fn main_token_action_operation(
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

fn main_token_action_signature_prefix(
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

fn ensure_main_token_action_supported(
    action: &runtime::Action,
) -> Result<(), MainTokenActionAuthError> {
    main_token_action_operation(action).map(|_| ())
}

fn normalize_required_field(raw: &str, label: &str) -> Result<String, MainTokenActionAuthError> {
    crate::auth_field_support::normalize_required_field(raw, label)
        .map_err(MainTokenActionAuthError::InvalidRequest)
}

fn normalize_public_key_field(raw: &str, label: &str) -> Result<String, MainTokenActionAuthError> {
    crate::auth_field_support::normalize_public_key_field(raw, label)
        .map_err(MainTokenActionAuthError::InvalidRequest)
}

fn signing_key_from_hex(
    private_key_hex: &str,
    label: &str,
) -> Result<SigningKey, MainTokenActionAuthError> {
    crate::auth_field_support::signing_key_from_hex(private_key_hex, label)
        .map_err(MainTokenActionAuthError::InvalidRequest)
}

fn verify_keypair_match(
    signing_key: &SigningKey,
    public_key_hex: &str,
    label: &str,
) -> Result<(), MainTokenActionAuthError> {
    crate::auth_field_support::verify_keypair_match(signing_key, public_key_hex, label)
        .map_err(MainTokenActionAuthError::InvalidRequest)
}

fn decode_hex_array<const N: usize>(
    raw: &str,
    label: &str,
) -> Result<[u8; N], MainTokenActionAuthError> {
    crate::auth_field_support::decode_hex_array(raw, label)
        .map_err(MainTokenActionAuthError::InvalidRequest)
}

#[cfg(test)]
#[path = "runtime_action_auth_tests.rs"]
mod compatibility_tests;
