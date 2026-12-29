//! Dark #8337: typed Main Token proof verification with admitted work.
//! Node retains its controller-slot/allowlist policy and execution authority.
use super::*;
use oasis7_wasm_abi::{CanonicalCborStreamError as WorkError, CapabilityCanonicalWorkV1};
use std::mem::size_of;

#[derive(Debug)]
pub struct PaidVerifiedMainTokenActionAuthV1<C> {
    verified: VerifiedMainTokenActionAuth,
    _fee: C,
}
impl<C> PaidVerifiedMainTokenActionAuthV1<C> {
    pub fn verified(&self) -> &VerifiedMainTokenActionAuth {
        &self.verified
    }
}

#[derive(Debug)]
pub struct PaidMainTokenAuthRefusalV1<C> {
    error: MainTokenActionAuthError,
    _fee: C,
}
impl<C> PaidMainTokenAuthRefusalV1<C> {
    pub fn error(&self) -> &MainTokenActionAuthError {
        &self.error
    }
}
#[derive(Debug)]
pub enum PaidMainTokenAuthErrorV1<C> {
    Work(WorkError),
    Protocol(PaidMainTokenAuthRefusalV1<C>),
}
impl<C> From<WorkError> for PaidMainTokenAuthErrorV1<C> {
    fn from(error: WorkError) -> Self {
        Self::Work(error)
    }
}
impl<C> std::fmt::Display for PaidMainTokenAuthErrorV1<C> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Work(error) => error.fmt(f),
            Self::Protocol(error) => error.error.fmt(f),
        }
    }
}

enum CoreFailure {
    Protocol(MainTokenActionAuthError),
    Work(WorkError),
}
impl From<MainTokenActionAuthError> for CoreFailure {
    fn from(error: MainTokenActionAuthError) -> Self {
        Self::Protocol(error)
    }
}
impl From<crate::ClientSigningError> for CoreFailure {
    fn from(error: crate::ClientSigningError) -> Self {
        Self::Protocol(error.into())
    }
}
impl From<WorkError> for CoreFailure {
    fn from(error: WorkError) -> Self {
        Self::Work(error)
    }
}

fn layout_error() -> WorkError {
    WorkError::ResourceLimited("main token verification scratch layout")
}
fn add(a: usize, b: usize) -> Result<usize, WorkError> {
    a.checked_add(b).ok_or_else(layout_error)
}
fn mul(a: usize, b: usize) -> Result<usize, WorkError> {
    a.checked_mul(b).ok_or_else(layout_error)
}
fn scan<A: CapabilityCanonicalWorkV1>(source: &A, text: &str) -> Result<(), WorkError> {
    source.charge_work(1, 0)?;
    for part in text.as_bytes().chunks(8192) {
        // The original normalization, comparison and fixed-hex predicates
        // traverse borrowed bytes. Prepay a conservative eight scans.
        let bytes = (part.len() as u64) * 8;
        source.charge_work(1 + bytes, bytes)?;
    }
    Ok(())
}
fn binding_text(action: &runtime::Action) -> &str {
    match action {
        runtime::Action::TransferMainToken {
            from_account_id, ..
        } => from_account_id,
        runtime::Action::FundMainTokenTreasury {
            funder_account_id, ..
        } => funder_account_id,
        runtime::Action::ClaimMainTokenVesting { beneficiary, .. } => beneficiary,
        runtime::Action::TopUpRestrictedStarterClaimLiveopsPool {
            controller_account_id,
            ..
        }
        | runtime::Action::UpdateRestrictedStarterClaimAdminRegistry {
            controller_account_id,
            ..
        } => controller_account_id,
        runtime::Action::ClaimAgent {
            owner_account_id, ..
        }
        | runtime::Action::ReleaseAgentClaim {
            owner_account_id, ..
        } => owner_account_id.as_deref().unwrap_or(""),
        _ => "",
    }
}

/// Verify the original typed proof, including the historical transfer binding
/// and threshold duplicate checks. The result is not a controller allowlist
/// verdict. The same legacy core selects all business and signature predicates;
/// only its signing image and curve work are supplied by this fixed adapter.
pub fn verify_main_token_runtime_action_auth_with_work_v1<A: CapabilityCanonicalWorkV1>(
    action: &runtime::Action,
    proof: &MainTokenActionAuthProof,
    maximum_signing_bytes: usize,
    source: &A,
) -> Result<PaidVerifiedMainTokenActionAuthV1<A::Charge>, PaidMainTokenAuthErrorV1<A::Charge>> {
    verify_main_token_runtime_action_auth_inner_with_work_v1(
        action,
        proof,
        None,
        maximum_signing_bytes,
        source,
    )
}

pub fn verify_main_token_runtime_action_auth_for_chain_with_work_v1<
    A: CapabilityCanonicalWorkV1,
>(
    action: &runtime::Action,
    proof: &MainTokenActionAuthProof,
    expected_chain_id: &str,
    maximum_signing_bytes: usize,
    source: &A,
) -> Result<PaidVerifiedMainTokenActionAuthV1<A::Charge>, PaidMainTokenAuthErrorV1<A::Charge>> {
    verify_main_token_runtime_action_auth_inner_with_work_v1(
        action,
        proof,
        Some(expected_chain_id),
        maximum_signing_bytes,
        source,
    )
}

fn verify_main_token_runtime_action_auth_inner_with_work_v1<A: CapabilityCanonicalWorkV1>(
    action: &runtime::Action,
    proof: &MainTokenActionAuthProof,
    expected_chain_id: Option<&str>,
    maximum_signing_bytes: usize,
    source: &A,
) -> Result<PaidVerifiedMainTokenActionAuthV1<A::Charge>, PaidMainTokenAuthErrorV1<A::Charge>> {
    if !source.is_metered() {
        return Err(WorkError::Invalid("main token verifier requires metered source").into());
    }
    source.charge_work(1, 0)?;
    // Unsupported Debug formatting can traverse arbitrary Action graphs. The
    // paid entry is closed to the six actual signing variants.
    if !main_token_action_auth_required(action) {
        return Err(WorkError::Invalid("unsupported main token signing action").into());
    }
    let binding = binding_text(action);
    scan(source, &proof.account_id)?;
    scan(source, binding)?;
    if let Some(chain_id) = &proof.chain_id {
        scan(source, chain_id)?;
    }
    if let Some(expected) = expected_chain_id {
        scan(source, expected)?;
    }
    if let runtime::Action::TransferMainToken {
        chain_id: Some(transfer_chain_id),
        ..
    } = action
    {
        scan(source, transfer_chain_id)?;
    }
    if let Some(AgentClaimInlineFields {
        claimer,
        target,
        owner_account_id: owner_opt,
        chain_id: act_cid,
        public_key: act_pk,
        signature: act_sig,
        ..
    }) = agent_claim_inline_fields(action)
    {
        scan(source, claimer)?;
        scan(source, target)?;
        if let Some(owner) = owner_opt {
            scan(source, owner)?;
        }
        if let Some(cid) = act_cid {
            scan(source, cid)?;
        }
        if let Some(pk) = act_pk {
            scan(source, pk)?;
        }
        if let Some(sig) = act_sig {
            scan(source, sig)?;
        }
    }
    let threshold = proof.scheme == MainTokenActionAuthScheme::ThresholdEd25519;
    let n = if threshold {
        proof.participant_signatures.len()
    } else {
        1
    };
    if threshold {
        let comparisons = u64::try_from(n).map_err(|_| layout_error())?;
        let compare_bytes = comparisons.checked_mul(64).ok_or_else(layout_error)?;
        for participant in &proof.participant_signatures {
            scan(source, &participant.public_key)?;
            scan(source, &participant.signature)?;
            // At most n fixed-width key comparisons, including a duplicate.
            source.charge_work(1 + comparisons, compare_bytes)?;
            source.charge_work(128, 128)?;
        }
    } else {
        if let Some(key) = &proof.public_key {
            scan(source, key)?;
        }
        if let Some(signature) = &proof.signature {
            scan(source, signature)?;
        }
        source.charge_work(128, 128)?;
    }
    // The legacy result holds one normalized account and one 64-byte key
    // per signer, with a fixed vector backing. It never retains a signing image.
    let output = add(
        add(
            size_of::<PaidVerifiedMainTokenActionAuthV1<A::Charge>>(),
            proof.account_id.len(),
        )?,
        mul(n, size_of::<String>() + 64)?,
    )?;
    // The closed refusal format includes at most the account/binding strings,
    // or fixed-length key/hex/curve diagnostics. Bound String's geometric
    // formatting growth separately from the exact requested BTree backing.
    // The fixed allowance also covers short normalization/key temporaries.
    let refusal = add(mul(add(proof.account_id.len(), binding.len())?, 8)?, 4096)?;
    let tree = if threshold {
        oasis7_proto::memory_budget::requested_btree_bytes::<String, ()>(n)
            .ok_or_else(layout_error)?
    } else {
        0
    };
    let scratch = add(
        add(size_of::<PaidMainTokenAuthRefusalV1<A::Charge>>(), refusal)?,
        add(tree, if threshold { mul(n, 64)? } else { 0 })?,
    )?;
    source.charge_work(1, output as u64)?;
    let output_fee = source.reserve(output)?;
    source.charge_work(1, scratch as u64)?;
    let scratch_fee = source.reserve(scratch)?;
    let result = verify_main_token_runtime_action_auth_with::<CoreFailure, _>(
        action,
        proof,
        expected_chain_id,
        &mut |account, key| {
            let mut bytes = [0u8; 32];
            hex::decode_to_slice(key, &mut bytes)
                .map_err(|_| WorkError::Invalid("normalized main token key"))?;
            Ok(build_paid_main_token_signing_image_with_context_v1(
                action,
                account,
                proof.chain_id.as_deref(),
                proof.controller_nonce,
                &bytes,
                maximum_signing_bytes,
                source,
            )?)
        },
        &mut |n| {
            let n = u64::try_from(n).map_err(|_| layout_error())?;
            source.charge_work(
                1 + n.div_ceil(128),
                n.checked_add(96).ok_or_else(layout_error)?,
            )?;
            Ok(())
        },
    );
    match result {
        Ok(verified) => {
            source.charge_work(0, 0)?;
            let capacity = verified.signer_public_keys.iter().try_fold(
                add(
                    add(
                        size_of::<PaidVerifiedMainTokenActionAuthV1<A::Charge>>(),
                        verified.account_id.capacity(),
                    )?,
                    mul(verified.signer_public_keys.capacity(), size_of::<String>())?,
                )?,
                |total, key| add(total, key.capacity()),
            )?;
            if capacity > output {
                return Err(layout_error().into());
            }
            drop(scratch_fee);
            Ok(PaidVerifiedMainTokenActionAuthV1 {
                verified,
                _fee: output_fee,
            })
        }
        Err(CoreFailure::Work(error)) => Err(error.into()),
        Err(CoreFailure::Protocol(error)) => {
            let message = match &error {
                MainTokenActionAuthError::InvalidRequest(s)
                | MainTokenActionAuthError::InvalidSignature(s)
                | MainTokenActionAuthError::AccountMismatch(s)
                | MainTokenActionAuthError::UnsupportedAction(s) => s,
            };
            if message.capacity() > refusal {
                return Err(layout_error().into());
            }
            source.charge_work(1, message.len() as u64)?;
            drop(output_fee);
            Err(PaidMainTokenAuthErrorV1::Protocol(
                PaidMainTokenAuthRefusalV1 {
                    error,
                    _fee: scratch_fee,
                },
            ))
        }
    }
}
