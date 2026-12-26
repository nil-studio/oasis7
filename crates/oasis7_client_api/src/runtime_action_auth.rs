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
    action: MainTokenActionSigningPayload<'a>,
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

fn is_legacy_noncanonical_transfer_signing_account(
    action: &runtime::Action,
    account_id: &str,
    signer_public_key_hex: &str,
) -> bool {
    let runtime::Action::TransferMainToken {
        from_account_id, ..
    } = action
    else {
        return false;
    };
    let account_id = account_id.trim();
    const CANONICAL_ACCOUNT_PREFIX: &str = "oc:pk:";
    let canonical_prefix = CANONICAL_ACCOUNT_PREFIX;
    if account_id
        .get(..canonical_prefix.len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(canonical_prefix))
    {
        return false;
    }
    account_id == from_account_id.trim()
        && account_id != main_token_account_id_from_node_public_key(signer_public_key_hex)
}

pub fn sign_main_token_runtime_action_auth(
    action: &runtime::Action,
    account_id: &str,
    signer_public_key_hex: &str,
    signer_private_key_hex: &str,
) -> Result<MainTokenActionAuthProof, MainTokenActionAuthError> {
    ensure_main_token_action_supported(action)?;
    if let Some(transfer) = MainTokenTransferSigningData::from_runtime_action(action)
        && !is_legacy_noncanonical_transfer_signing_account(
            action,
            account_id,
            signer_public_key_hex,
        )
    {
        return sign_transfer_borrowed(
            transfer,
            account_id,
            signer_public_key_hex,
            signer_private_key_hex,
        )
        .map_err(map_client_signing_error);
    }
    // Keep the old signing-only compatibility path for callers that use
    // player/agent account IDs instead of canonical oc:pk accounts. The
    // verifier still enforces canonical account binding.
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
    let payload =
        build_main_token_action_signing_payload(action, account_id.as_str(), public_key.as_str())?;
    let signature: Signature = signing_key.sign(payload.as_slice());
    Ok(MainTokenActionAuthProof {
        scheme: MainTokenActionAuthScheme::Ed25519,
        account_id,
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
    ensure_main_token_action_supported(action)?;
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
        let payload = build_main_token_action_signing_payload(
            action,
            account_id.as_str(),
            public_key.as_str(),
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
        &mut |account, key| build_main_token_action_signing_payload(action, account, key),
        &mut |_| Ok(()),
    )
}

fn verify_main_token_runtime_action_auth_with<E, P: AsRef<[u8]>>(
    action: &runtime::Action,
    proof: &MainTokenActionAuthProof,
    image: &mut impl FnMut(&str, &str) -> Result<P, E>,
    before_curve: &mut impl FnMut(usize) -> Result<(), E>,
) -> Result<VerifiedMainTokenActionAuth, E>
where
    E: From<MainTokenActionAuthError> + From<crate::ClientSigningError>,
{
    ensure_main_token_action_supported(action)?;
    if let Some(transfer) = MainTokenTransferSigningData::from_runtime_action(action) {
        // A1 owns the single-signer transfer proof. Threshold proofs remain
        // runtime-local because the client API deliberately does not model
        // participant signatures or threshold policy.
        if proof.scheme == MainTokenActionAuthScheme::Ed25519 {
            return verify_transfer_borrowed_with_image(
                transfer,
                proof,
                |_, account, key| image(account, key),
                before_curve,
            );
        }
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

fn build_main_token_action_signing_payload(
    action: &runtime::Action,
    account_id: &str,
    public_key: &str,
) -> Result<Vec<u8>, MainTokenActionAuthError> {
    if let Some(transfer) = MainTokenTransferSigningData::from_runtime_action(action) {
        return build_transfer_signing_payload_borrowed(transfer, account_id, public_key)
            .map_err(map_client_signing_error);
    }
    let envelope = main_token_signing_envelope(action, account_id, public_key)?;
    serde_json::to_vec(&envelope).map_err(|err| {
        MainTokenActionAuthError::InvalidRequest(format!(
            "encode main token auth signing payload failed: {err}"
        ))
    })
}

fn main_token_signing_envelope<'a>(
    action: &'a runtime::Action,
    account_id: &'a str,
    public_key: &'a str,
) -> Result<MainTokenActionSigningEnvelope<'a>, MainTokenActionAuthError> {
    Ok(MainTokenActionSigningEnvelope {
        version: MAIN_TOKEN_ACTION_AUTH_PAYLOAD_VERSION,
        operation: main_token_action_operation(action)?,
        account_id,
        public_key,
        action: build_main_token_action_signing_action(action)?,
    })
}

// Dark #8337: paid signing DATA image; verifier and Node integration follow.
#[path = "runtime_action_auth_paid_image.rs"]
mod paid_image;
pub use paid_image::{PaidMainTokenSigningImageV1, build_paid_main_token_signing_image_v1};

// Dark #8337: same proof verifier with admitted scratch and paid JSON.
#[path = "runtime_action_auth_paid_verify.rs"]
mod paid_verify;
pub use paid_verify::{
    PaidMainTokenAuthErrorV1, PaidMainTokenAuthRefusalV1, PaidVerifiedMainTokenActionAuthV1,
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
mod compatibility_tests {
    use super::*;

    const BROWSER_V1_PRIVATE_KEY: &str =
        "c7a149783d4d97d4b36f6f97ae43eb71af7fe595b7f717d329c96be3e58fdc29";
    const BROWSER_V1_PUBLIC_KEY: &str =
        "fded5085f1e8099257b7bfb2346eb6bd4194c3351d8f97686b18cfcc5969e0a3";
    const BROWSER_V1_SIGNATURE: &str = "octransferauth:v1:339f5cb4fb637d1e9951cb8fe412f9ead2c2595447bdb7ecbf24fd5524487aa53325d626d18390fb5b19b5ec2e5efc621f2e71ab203ee80407d20ae6e476fc0e";
    const V2_PRIVATE_KEY: &str = "1111111111111111111111111111111111111111111111111111111111111111";
    const V2_PUBLIC_KEY: &str = "d04ab232742bb4ab3a1368bd4615e4e6d0224ab71a016baf8520a332c9778737";
    const V2_TO_ACCOUNT: &str =
        "oc:pk:204040e364c10f2bec9c1fe500a1cd4c247c89d650a01ed7e82caba867877c21";
    const V2_SIGNATURE: &str = "octransferauth:v2:3fd629a44b16b1be40f20354756d1823aaf07d612c9823dc61a6505a9615e808f58f039f38a5d60cfccd8cc354bf01f61ca1a1d3723a5585b2a45bd2870d9e02";

    fn browser_v1_action() -> runtime::Action {
        runtime::Action::TransferMainToken {
            from_account_id: format!("oc:pk:{BROWSER_V1_PUBLIC_KEY}"),
            to_account_id: "oc:pk:1111111111111111111111111111111111111111111111111111111111111111"
                .to_string(),
            amount: 1,
            nonce: 1,
            asset_id: None,
            memo: None,
            chain_id: None,
            network_id: None,
            tx_version: None,
            tx_type: None,
            valid_until_unix_ms: None,
            max_fee: None,
            fee_asset_id: None,
            application_payload_hash: None,
            client_request_id: None,
        }
    }

    fn v2_action() -> runtime::Action {
        runtime::Action::TransferMainToken {
            from_account_id: format!("oc:pk:{V2_PUBLIC_KEY}"),
            to_account_id: V2_TO_ACCOUNT.to_string(),
            amount: 9,
            nonce: 4,
            asset_id: Some("main_token".to_string()),
            memo: Some("bridge:deposit:alpha".to_string()),
            chain_id: Some("oasis7-main".to_string()),
            network_id: Some("prod".to_string()),
            tx_version: Some(2),
            tx_type: Some("asset_transfer".to_string()),
            valid_until_unix_ms: Some(1_900_000_000_000),
            max_fee: Some(42),
            fee_asset_id: Some("main_token".to_string()),
            application_payload_hash: Some("sha256:payload-alpha".to_string()),
            client_request_id: Some("client-alpha".to_string()),
        }
    }

    #[test]
    fn legacy_runtime_wrapper_preserves_browser_v1_vector() {
        let action = browser_v1_action();
        let account_id = format!("oc:pk:{BROWSER_V1_PUBLIC_KEY}");
        let expected_payload = format!(
            r#"{{"version":1,"operation":"transfer_main_token","account_id":"{account_id}","public_key":"{BROWSER_V1_PUBLIC_KEY}","action":{{"type":"TransferMainToken","data":{{"from_account_id":"{account_id}","to_account_id":"oc:pk:1111111111111111111111111111111111111111111111111111111111111111","amount":"1","nonce":1}}}}}}"#,
        );
        let payload = build_main_token_action_signing_payload(
            &action,
            account_id.as_str(),
            BROWSER_V1_PUBLIC_KEY,
        )
        .expect("browser v1 payload");
        assert_eq!(payload, expected_payload.as_bytes());

        let proof = sign_main_token_runtime_action_auth(
            &action,
            account_id.as_str(),
            BROWSER_V1_PUBLIC_KEY,
            BROWSER_V1_PRIVATE_KEY,
        )
        .expect("browser v1 proof");
        assert_eq!(proof.signature.as_deref(), Some(BROWSER_V1_SIGNATURE));
        verify_main_token_runtime_action_auth(&action, &proof).expect("browser v1 verify");
    }

    #[test]
    fn legacy_runtime_wrapper_keeps_noncanonical_signing_accounts_compatible() {
        let action = runtime::Action::TransferMainToken {
            from_account_id: "player:alice".to_string(),
            to_account_id: "player:bob".to_string(),
            amount: 9,
            nonce: 8,
            asset_id: None,
            memo: None,
            chain_id: None,
            network_id: None,
            tx_version: None,
            tx_type: None,
            valid_until_unix_ms: None,
            max_fee: None,
            fee_asset_id: None,
            application_payload_hash: None,
            client_request_id: None,
        };
        let proof = sign_main_token_runtime_action_auth(
            &action,
            "player:alice",
            BROWSER_V1_PUBLIC_KEY,
            BROWSER_V1_PRIVATE_KEY,
        )
        .expect("legacy noncanonical transfer signer");
        assert_eq!(proof.account_id, "player:alice");
        assert_eq!(proof.public_key.as_deref(), Some(BROWSER_V1_PUBLIC_KEY));
        assert!(
            proof
                .signature
                .as_deref()
                .is_some_and(|signature| signature.starts_with("octransferauth:v1:"))
        );
    }

    #[test]
    fn canonical_transfer_signing_keeps_a1_account_binding() {
        let action = browser_v1_action();
        let account_id = format!("oc:pk:{BROWSER_V1_PUBLIC_KEY}");
        let error = sign_main_token_runtime_action_auth(
            &action,
            account_id.as_str(),
            V2_PUBLIC_KEY,
            V2_PRIVATE_KEY,
        )
        .expect_err("canonical account must stay A1-bound");
        assert!(matches!(
            error,
            MainTokenActionAuthError::AccountMismatch(_)
        ));
    }

    #[test]
    fn legacy_runtime_wrapper_preserves_contextual_v2_vector() {
        let action = v2_action();
        let account_id = format!("oc:pk:{V2_PUBLIC_KEY}");
        let expected_payload = format!(
            r#"{{"version":1,"operation":"transfer_main_token","account_id":"{account_id}","public_key":"{V2_PUBLIC_KEY}","action":{{"type":"TransferMainToken","data":{{"from_account_id":"{account_id}","to_account_id":"{V2_TO_ACCOUNT}","amount":"9","nonce":4,"asset_id":"main_token","memo":"bridge:deposit:alpha","chain_id":"oasis7-main","network_id":"prod","tx_version":2,"tx_type":"asset_transfer","valid_until_unix_ms":1900000000000,"max_fee":"42","fee_asset_id":"main_token","application_payload_hash":"sha256:payload-alpha","client_request_id":"client-alpha"}}}}}}"#,
        );
        let payload =
            build_main_token_action_signing_payload(&action, account_id.as_str(), V2_PUBLIC_KEY)
                .expect("v2 payload");
        assert_eq!(payload, expected_payload.as_bytes());

        let proof = sign_main_token_runtime_action_auth(
            &action,
            account_id.as_str(),
            V2_PUBLIC_KEY,
            V2_PRIVATE_KEY,
        )
        .expect("v2 proof");
        assert_eq!(proof.signature.as_deref(), Some(V2_SIGNATURE));
        verify_main_token_runtime_action_auth(&action, &proof).expect("v2 verify");
    }

    #[test]
    fn legacy_runtime_wrapper_keeps_threshold_transfer_verification_local() {
        let action = browser_v1_action();
        let account_id = format!("oc:pk:{BROWSER_V1_PUBLIC_KEY}");
        let proof = sign_threshold_main_token_runtime_action_auth(
            &action,
            account_id.as_str(),
            2,
            &[
                (BROWSER_V1_PUBLIC_KEY, BROWSER_V1_PRIVATE_KEY),
                (V2_PUBLIC_KEY, V2_PRIVATE_KEY),
            ],
        )
        .expect("threshold transfer proof");
        assert_eq!(proof.scheme, MainTokenActionAuthScheme::ThresholdEd25519);
        let error = verify_main_token_runtime_action_auth(&action, &proof)
            .expect_err("runtime threshold transfer binding remains explicit");
        assert!(matches!(
            error,
            MainTokenActionAuthError::InvalidRequest(message)
                if message == "main token auth public key is required for transfer binding"
        ));
    }

    #[test]
    fn fund_treasury_auth_enforces_oc_pk_ed25519_and_supports_controller_threshold() {
        let oc_pk = format!("oc:pk:{V2_PUBLIC_KEY}");
        let personal = runtime::Action::FundMainTokenTreasury {
            funding_id: "fund-ocpk".into(),
            funder_account_id: oc_pk.clone(),
            target_bucket_id: "ecosystem_pool".into(),
            amount: 50,
            nonce: 1,
            memo: None,
        };
        let proof =
            sign_main_token_runtime_action_auth(&personal, &oc_pk, V2_PUBLIC_KEY, V2_PRIVATE_KEY)
                .unwrap();
        assert_eq!(
            verify_main_token_runtime_action_auth(&personal, &proof)
                .unwrap()
                .account_id,
            oc_pk
        );
        assert!(
            sign_threshold_main_token_runtime_action_auth(
                &personal,
                &oc_pk,
                1,
                &[(V2_PUBLIC_KEY, V2_PRIVATE_KEY)],
            )
            .and_then(|p| verify_main_token_runtime_action_auth(&personal, &p))
            .is_err()
        );
    }
}
