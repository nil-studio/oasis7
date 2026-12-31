use crate::chain_transfer_wire::MainTokenWireAmount;
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};

pub const MAIN_TOKEN_ACTION_AUTH_PAYLOAD_VERSION: u8 = 1;
pub const MAIN_TOKEN_SIGNING_CHAIN_ID_MAX_LEN: usize = 128;
pub const MAIN_TOKEN_TRANSFER_AUTH_SIGNATURE_V2_PREFIX: &str = "octransferauth:v2:";
pub const TRANSFER_TX_VERSION_V2: u8 = 2;
pub const TRANSFER_TX_TYPE_ASSET_TRANSFER: &str = "asset_transfer";

pub fn validate_signing_chain_id(raw: Option<&str>) -> Result<&str, &'static str> {
    let Some(raw) = raw else {
        return Err("main token signing chain_id is required");
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("main token signing chain_id cannot be empty");
    }
    if trimmed != raw {
        return Err("main token signing chain_id cannot contain leading or trailing whitespace");
    }
    if trimmed.len() > MAIN_TOKEN_SIGNING_CHAIN_ID_MAX_LEN {
        return Err("main token signing chain_id exceeds maximum length (128 bytes)");
    }
    if trimmed.eq_ignore_ascii_case("unbound") {
        return Err("main token signing chain_id cannot be 'unbound'");
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
    {
        return Err(
            "main token signing chain_id contains invalid characters (allowed: [A-Za-z0-9._:-])",
        );
    }
    Ok(trimmed)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MainTokenTransfer {
    pub from_account_id: String,
    pub to_account_id: String,
    #[serde(with = "crate::chain_transfer_wire::main_token_wire_amount")]
    pub amount: MainTokenWireAmount,
    pub nonce: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chain_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tx_version: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tx_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub valid_until_unix_ms: Option<i64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::chain_transfer_wire::main_token_wire_amount::option"
    )]
    pub max_fee: Option<MainTokenWireAmount>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fee_asset_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub application_payload_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_request_id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::chain_transfer_wire::main_token_wire_amount::option"
    )]
    pub priority_tip: Option<MainTokenWireAmount>,
}

pub type MainTokenTransferRequest = MainTokenTransfer;

impl MainTokenTransfer {
    /// Construct the current v2 asset-transfer request used by the launcher.
    pub fn new(
        from_account_id: impl Into<String>,
        to_account_id: impl Into<String>,
        amount: MainTokenWireAmount,
        nonce: u64,
    ) -> Self {
        Self {
            from_account_id: from_account_id.into(),
            to_account_id: to_account_id.into(),
            amount,
            nonce,
            asset_id: Some("main_token".to_string()),
            memo: None,
            chain_id: None,
            network_id: None,
            tx_version: Some(TRANSFER_TX_VERSION_V2),
            tx_type: Some(TRANSFER_TX_TYPE_ASSET_TRANSFER.to_string()),
            valid_until_unix_ms: None,
            max_fee: None,
            fee_asset_id: None,
            application_payload_hash: None,
            client_request_id: None,
            priority_tip: None,
        }
    }

    pub fn new_for_chain(
        chain_id: impl Into<String>,
        from_account_id: impl Into<String>,
        to_account_id: impl Into<String>,
        amount: MainTokenWireAmount,
        nonce: u64,
    ) -> Self {
        Self::new(from_account_id, to_account_id, amount, nonce).with_chain_id(chain_id)
    }

    pub fn with_chain_id(mut self, chain_id: impl Into<String>) -> Self {
        self.chain_id = Some(chain_id.into());
        self
    }

    pub fn signature_prefix(&self) -> &'static str {
        MainTokenTransferSigningData::from(self).signature_prefix()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MainTokenActionAuthScheme {
    Ed25519,
    ThresholdEd25519,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MainTokenActionParticipantSignature {
    pub public_key: String,
    pub signature: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MainTokenActionAuthProof {
    pub scheme: MainTokenActionAuthScheme,
    pub account_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chain_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub controller_nonce: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub threshold: Option<u16>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub participant_signatures: Vec<MainTokenActionParticipantSignature>,
}

pub type SignedMainTokenTransfer = MainTokenActionAuthProof;

/// The wire request shape consumed by the existing chain transfer endpoint.
/// Authentication fields intentionally stay alongside the transfer fields;
/// this is not the nested runtime consensus envelope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedMainTokenTransferRequest {
    #[serde(flatten)]
    pub transfer: MainTokenTransfer,
    pub public_key: String,
    pub signature: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedMainTokenActionAuth {
    pub account_id: String,
    pub signer_public_keys: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientSigningError {
    InvalidRequest(String),
    InvalidSignature(String),
    AccountMismatch(String),
}

impl std::fmt::Display for ClientSigningError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidRequest(message)
            | Self::InvalidSignature(message)
            | Self::AccountMismatch(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for ClientSigningError {}

#[derive(Debug, Serialize)]
struct MainTokenTransferSigningEnvelope<'a> {
    version: u8,
    operation: &'static str,
    account_id: &'a str,
    public_key: &'a str,
    action: MainTokenTransferAction<'a>,
}

#[derive(Debug, Serialize)]
#[serde(tag = "type", content = "data")]
enum MainTokenTransferAction<'a> {
    TransferMainToken(MainTokenTransferSigningData<'a>),
}

#[derive(Debug, Clone, Copy, Serialize)]
pub(super) struct MainTokenTransferSigningData<'a> {
    from_account_id: &'a str,
    to_account_id: &'a str,
    #[serde(with = "crate::chain_transfer_wire::main_token_wire_amount")]
    amount: MainTokenWireAmount,
    nonce: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    asset_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    memo: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) chain_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    network_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tx_version: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tx_type: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    valid_until_unix_ms: Option<i64>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        with = "crate::chain_transfer_wire::main_token_wire_amount::option"
    )]
    max_fee: Option<MainTokenWireAmount>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fee_asset_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    application_payload_hash: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    client_request_id: Option<&'a str>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        with = "crate::chain_transfer_wire::main_token_wire_amount::option"
    )]
    priority_tip: Option<MainTokenWireAmount>,
}

impl<'a> From<&'a MainTokenTransfer> for MainTokenTransferSigningData<'a> {
    fn from(transfer: &'a MainTokenTransfer) -> Self {
        Self {
            from_account_id: transfer.from_account_id.as_str(),
            to_account_id: transfer.to_account_id.as_str(),
            amount: transfer.amount,
            nonce: transfer.nonce,
            asset_id: transfer.asset_id.as_deref(),
            memo: transfer.memo.as_deref(),
            chain_id: transfer.chain_id.as_deref(),
            network_id: transfer.network_id.as_deref(),
            tx_version: transfer.tx_version,
            tx_type: transfer.tx_type.as_deref(),
            valid_until_unix_ms: transfer.valid_until_unix_ms,
            max_fee: transfer.max_fee,
            fee_asset_id: transfer.fee_asset_id.as_deref(),
            application_payload_hash: transfer.application_payload_hash.as_deref(),
            client_request_id: transfer.client_request_id.as_deref(),
            priority_tip: transfer.priority_tip,
        }
    }
}

impl<'a> MainTokenTransferSigningData<'a> {
    pub(super) fn from_runtime_action(
        action: &'a oasis7_agent_api::world_action::Action,
    ) -> Option<Self> {
        let oasis7_agent_api::world_action::Action::TransferMainToken {
            from_account_id,
            to_account_id,
            amount,
            nonce,
            asset_id,
            memo,
            chain_id,
            network_id,
            tx_version,
            tx_type,
            valid_until_unix_ms,
            max_fee,
            fee_asset_id,
            application_payload_hash,
            client_request_id,
            priority_tip,
        } = action
        else {
            return None;
        };
        Some(Self {
            from_account_id: from_account_id.as_str(),
            to_account_id: to_account_id.as_str(),
            amount: *amount,
            nonce: *nonce,
            asset_id: asset_id.as_deref(),
            memo: memo.as_deref(),
            chain_id: chain_id.as_deref(),
            network_id: network_id.as_deref(),
            tx_version: *tx_version,
            tx_type: tx_type.as_deref(),
            valid_until_unix_ms: *valid_until_unix_ms,
            max_fee: *max_fee,
            fee_asset_id: fee_asset_id.as_deref(),
            application_payload_hash: application_payload_hash.as_deref(),
            client_request_id: client_request_id.as_deref(),
            priority_tip: *priority_tip,
        })
    }

    pub(super) fn signature_prefix(&self) -> &'static str {
        MAIN_TOKEN_TRANSFER_AUTH_SIGNATURE_V2_PREFIX
    }
}

pub fn build_main_token_transfer_signing_payload(
    transfer: &MainTokenTransfer,
    account_id: &str,
    signer_public_key_hex: &str,
) -> Result<Vec<u8>, ClientSigningError> {
    build_transfer_signing_payload_borrowed(transfer.into(), account_id, signer_public_key_hex)
}

pub(super) fn build_transfer_signing_payload_borrowed(
    transfer: MainTokenTransferSigningData<'_>,
    account_id: &str,
    signer_public_key_hex: &str,
) -> Result<Vec<u8>, ClientSigningError> {
    validate_signing_chain_id(transfer.chain_id)
        .map_err(|msg| ClientSigningError::InvalidRequest(msg.to_string()))?;
    let account_id = normalize_required(account_id, "main token auth account_id")?;
    let public_key = normalize_public_key(signer_public_key_hex)?;
    let envelope = transfer_signing_envelope(transfer, account_id.as_str(), public_key.as_str());
    serde_json::to_vec(&envelope).map_err(|err| {
        ClientSigningError::InvalidRequest(format!(
            "encode main token auth signing payload failed: {err}"
        ))
    })
}

pub(super) fn transfer_signing_envelope<'a>(
    transfer: MainTokenTransferSigningData<'a>,
    account_id: &'a str,
    public_key: &'a str,
) -> impl Serialize + 'a {
    MainTokenTransferSigningEnvelope {
        version: MAIN_TOKEN_ACTION_AUTH_PAYLOAD_VERSION,
        operation: "transfer_main_token",
        account_id,
        public_key,
        action: MainTokenTransferAction::TransferMainToken(transfer),
    }
}

pub fn build_transfer_signing_payload(
    transfer: &MainTokenTransfer,
    account_id: &str,
    signer_public_key_hex: &str,
) -> Result<Vec<u8>, ClientSigningError> {
    build_main_token_transfer_signing_payload(transfer, account_id, signer_public_key_hex)
}

pub fn main_token_transfer_signing_payload(
    transfer: &MainTokenTransfer,
    account_id: &str,
    signer_public_key_hex: &str,
) -> Result<Vec<u8>, ClientSigningError> {
    build_main_token_transfer_signing_payload(transfer, account_id, signer_public_key_hex)
}

pub fn sign_main_token_transfer(
    transfer: &MainTokenTransfer,
    account_id: &str,
    signer_public_key_hex: &str,
    signer_private_key_hex: &str,
) -> Result<MainTokenActionAuthProof, ClientSigningError> {
    sign_transfer_borrowed(
        transfer.into(),
        account_id,
        signer_public_key_hex,
        signer_private_key_hex,
    )
}

pub(super) fn sign_transfer_borrowed(
    transfer: MainTokenTransferSigningData<'_>,
    account_id: &str,
    signer_public_key_hex: &str,
    signer_private_key_hex: &str,
) -> Result<MainTokenActionAuthProof, ClientSigningError> {
    let account_id = normalize_required(account_id, "main token auth account_id")?;
    let public_key = normalize_public_key(signer_public_key_hex)?;
    if transfer.from_account_id.trim() != account_id {
        return Err(ClientSigningError::AccountMismatch(format!(
            "main token auth account_id does not match transfer from_account_id: expected={} actual={account_id}",
            transfer.from_account_id.trim()
        )));
    }
    let expected_account = format!("oc:pk:{public_key}");
    if account_id != expected_account {
        return Err(ClientSigningError::AccountMismatch(format!(
            "main token auth account_id does not match signer public key: expected={expected_account} actual={account_id}"
        )));
    }
    let private_key =
        decode_hex_array::<32>(signer_private_key_hex, "main token auth signer private key")?;
    let signing_key = SigningKey::from_bytes(&private_key);
    let expected_public_key = hex::encode(signing_key.verifying_key().to_bytes());
    if expected_public_key != public_key {
        return Err(ClientSigningError::InvalidRequest(format!(
            "main token auth signer public key does not match private key: expected={expected_public_key} actual={public_key}"
        )));
    }
    let chain_id = validate_signing_chain_id(transfer.chain_id)
        .map_err(|msg| ClientSigningError::InvalidRequest(msg.to_string()))?;
    let payload = build_transfer_signing_payload_borrowed(
        transfer,
        account_id.as_str(),
        public_key.as_str(),
    )?;
    let signature: Signature = signing_key.sign(payload.as_slice());
    Ok(MainTokenActionAuthProof {
        scheme: MainTokenActionAuthScheme::Ed25519,
        account_id,
        chain_id: Some(chain_id.to_string()),
        controller_nonce: None,
        public_key: Some(public_key),
        signature: Some(format!(
            "{}{}",
            transfer.signature_prefix(),
            hex::encode(signature.to_bytes())
        )),
        threshold: None,
        participant_signatures: Vec::new(),
    })
}

pub fn sign_main_token_transfer_request(
    transfer: &MainTokenTransferRequest,
    account_id: &str,
    signer_public_key_hex: &str,
    signer_private_key_hex: &str,
) -> Result<MainTokenActionAuthProof, ClientSigningError> {
    sign_main_token_transfer(
        transfer,
        account_id,
        signer_public_key_hex,
        signer_private_key_hex,
    )
}

pub fn build_signed_main_token_transfer_request(
    transfer: &MainTokenTransfer,
    proof: &MainTokenActionAuthProof,
) -> Result<SignedMainTokenTransferRequest, ClientSigningError> {
    if proof.scheme != MainTokenActionAuthScheme::Ed25519 {
        return Err(ClientSigningError::InvalidRequest(
            "main token transfer request requires ed25519 proof".into(),
        ));
    }
    let public_key = normalize_public_key(proof.public_key.as_deref().ok_or_else(|| {
        ClientSigningError::InvalidRequest("main token auth public_key is required".into())
    })?)?;
    let signature = proof.signature.clone().ok_or_else(|| {
        ClientSigningError::InvalidRequest("main token auth signature is required".into())
    })?;
    Ok(SignedMainTokenTransferRequest {
        transfer: transfer.clone(),
        public_key,
        signature,
    })
}

pub fn sign_transfer(
    transfer: &MainTokenTransfer,
    account_id: &str,
    signer_public_key_hex: &str,
    signer_private_key_hex: &str,
) -> Result<MainTokenActionAuthProof, ClientSigningError> {
    sign_main_token_transfer(
        transfer,
        account_id,
        signer_public_key_hex,
        signer_private_key_hex,
    )
}

pub fn verify_main_token_transfer_signature(
    transfer: &MainTokenTransfer,
    proof: &MainTokenActionAuthProof,
) -> Result<VerifiedMainTokenActionAuth, ClientSigningError> {
    verify_transfer_borrowed(transfer.into(), proof)
}

pub(super) fn verify_transfer_borrowed(
    transfer: MainTokenTransferSigningData<'_>,
    proof: &MainTokenActionAuthProof,
) -> Result<VerifiedMainTokenActionAuth, ClientSigningError> {
    verify_transfer_borrowed_with_image(
        transfer,
        proof,
        build_transfer_signing_payload_borrowed,
        |_| Ok(()),
    )
}

pub(super) fn verify_transfer_borrowed_with_image<'a, E, P: AsRef<[u8]>>(
    transfer: MainTokenTransferSigningData<'a>,
    proof: &MainTokenActionAuthProof,
    image: impl FnOnce(MainTokenTransferSigningData<'a>, &str, &str) -> Result<P, E>,
    before_curve: impl FnOnce(usize) -> Result<(), E>,
) -> Result<VerifiedMainTokenActionAuth, E>
where
    E: From<ClientSigningError>,
{
    if proof.scheme != MainTokenActionAuthScheme::Ed25519 {
        return Err(ClientSigningError::InvalidRequest(
            "main token transfer verification requires ed25519 proof".into(),
        )
        .into());
    }
    if proof.controller_nonce.is_some() {
        return Err(ClientSigningError::InvalidRequest(
            "main token transfer proof cannot carry controller_nonce".into(),
        )
        .into());
    }
    let transfer_chain_id = validate_signing_chain_id(transfer.chain_id)
        .map_err(|msg| ClientSigningError::InvalidRequest(msg.to_string()))?;
    if let Some(proof_chain_id) = proof.chain_id.as_deref() {
        let proof_chain_id = validate_signing_chain_id(Some(proof_chain_id))
            .map_err(|msg| ClientSigningError::InvalidRequest(msg.to_string()))?;
        if proof_chain_id != transfer_chain_id {
            return Err(ClientSigningError::InvalidRequest(
                "main token transfer proof chain_id does not match transfer chain_id".into(),
            )
            .into());
        }
    }
    let account_id = normalize_required(proof.account_id.as_str(), "main token auth account_id")?;
    let public_key = normalize_public_key(proof.public_key.as_deref().ok_or_else(|| {
        ClientSigningError::InvalidRequest("main token auth public_key is required".into())
    })?)?;
    if transfer.from_account_id.trim() != account_id {
        return Err(ClientSigningError::AccountMismatch(format!(
            "main token auth account_id does not match transfer from_account_id: expected={} actual={account_id}",
            transfer.from_account_id.trim()
        )).into());
    }
    let expected_account = format!("oc:pk:{public_key}");
    if account_id != expected_account {
        return Err(ClientSigningError::AccountMismatch(format!(
            "main token auth account_id does not match signer public key: expected={expected_account} actual={account_id}"
        )).into());
    }
    let signature = proof.signature.as_deref().ok_or_else(|| {
        ClientSigningError::InvalidRequest("main token auth signature is required".into())
    })?;
    let signature_hex = signature
        .strip_prefix(transfer.signature_prefix())
        .ok_or_else(|| {
            ClientSigningError::InvalidSignature(format!(
                "main token auth signature is not {}",
                transfer.signature_prefix()
            ))
        })?;
    let signature_bytes = decode_hex_array::<64>(signature_hex, "main token auth signature")?;
    let verifying_key_bytes =
        decode_hex_array::<32>(public_key.as_str(), "main token auth public key")?;
    let verifying_key = VerifyingKey::from_bytes(&verifying_key_bytes).map_err(|err| {
        ClientSigningError::InvalidRequest(format!(
            "parse main token auth public key failed: {err}"
        ))
    })?;
    let payload = image(transfer, account_id.as_str(), public_key.as_str())?;
    before_curve(payload.as_ref().len())?;
    verifying_key
        .verify(payload.as_ref(), &Signature::from_bytes(&signature_bytes))
        .map_err(|err| {
            ClientSigningError::InvalidSignature(format!(
                "verify main token auth signature failed: {err}"
            ))
        })?;
    Ok(VerifiedMainTokenActionAuth {
        account_id,
        signer_public_keys: vec![public_key],
    })
}

fn normalize_required(raw: &str, label: &str) -> Result<String, ClientSigningError> {
    let value = raw.trim();
    if value.is_empty() {
        return Err(ClientSigningError::InvalidRequest(format!(
            "{label} is empty"
        )));
    }
    Ok(value.to_string())
}

fn normalize_public_key(raw: &str) -> Result<String, ClientSigningError> {
    let bytes = decode_hex_array::<32>(raw.trim(), "main token auth signer public key")?;
    Ok(hex::encode(bytes))
}

fn decode_hex_array<const N: usize>(raw: &str, label: &str) -> Result<[u8; N], ClientSigningError> {
    decode_fixed_signing_hex(raw, label).map_err(ClientSigningError::InvalidRequest)
}

// Preserve hex::decode's error order (odd length, first invalid byte, then
// decoded length) without allocating an input-sized intermediate Vec.
pub(super) fn decode_fixed_signing_hex<const N: usize>(
    raw: &str,
    label: &str,
) -> Result<[u8; N], String> {
    let invalid = |err| format!("decode {label} failed: {err}");
    if !raw.len().is_multiple_of(2) {
        return Err(invalid(hex::FromHexError::OddLength));
    }
    let mut fixed = [0_u8; N];
    if raw.len() / 2 == N {
        hex::decode_to_slice(raw, &mut fixed).map_err(invalid)?;
        return Ok(fixed);
    }
    // The legacy allocating decoder reported invalid characters before the
    // caller's length check. Scan borrowed bytes to keep that precedence.
    for (index, byte) in raw.bytes().enumerate() {
        if !byte.is_ascii_hexdigit() {
            return Err(invalid(hex::FromHexError::InvalidHexCharacter {
                c: char::from(byte),
                index,
            }));
        }
    }
    Err(format!(
        "{label} length mismatch: expected {N} bytes, got {}",
        raw.len() / 2
    ))
}

#[cfg(test)]
mod borrowed_transfer_tests {
    use super::*;
    use oasis7_agent_api::world_action::Action;

    #[test]
    fn fixed_hex_preserves_legacy_bytes_and_error_precedence() {
        fn legacy<const N: usize>(raw: &str) -> Result<[u8; N], String> {
            let bytes = hex::decode(raw).map_err(|err| format!("decode key failed: {err}"))?;
            let len = bytes.len();
            bytes
                .try_into()
                .map_err(|_| format!("key length mismatch: expected {N} bytes, got {len}"))
        }

        let cases = [
            String::new(),
            "aB".into(),
            "aB00".into(),
            "aB00ff".into(),
            "abc".into(),
            "00g0".into(),
            "00g000".into(),
            "中文".into(),
            "0é0".into(),
            "00".repeat(4096),
            format!("{}g0", "00".repeat(4096)),
        ];
        for raw in cases {
            assert_eq!(
                decode_fixed_signing_hex::<2>(&raw, "key"),
                legacy::<2>(&raw)
            );
            assert_eq!(
                decode_fixed_signing_hex::<32>(&raw, "key"),
                legacy::<32>(&raw)
            );
            assert_eq!(
                decode_fixed_signing_hex::<64>(&raw, "key"),
                legacy::<64>(&raw)
            );
        }
    }

    #[test]
    fn runtime_signing_view_borrows_original_transfer_strings() {
        let action = Action::TransferMainToken {
            from_account_id: "source".into(),
            to_account_id: "destination".into(),
            amount: 7,
            nonce: 3,
            asset_id: Some("main_token".into()),
            memo: Some("borrowed memo".repeat(32)),
            chain_id: Some("chain".into()),
            network_id: Some("network".into()),
            tx_version: Some(2),
            tx_type: Some("asset_transfer".into()),
            valid_until_unix_ms: Some(500),
            max_fee: Some(2),
            fee_asset_id: Some("main_token".into()),
            application_payload_hash: Some("payload".into()),
            client_request_id: Some("request".into()),
            priority_tip: Some(1),
        };
        let view = MainTokenTransferSigningData::from_runtime_action(&action).unwrap();
        let Action::TransferMainToken {
            from_account_id,
            to_account_id,
            asset_id,
            memo,
            chain_id,
            network_id,
            tx_type,
            fee_asset_id,
            application_payload_hash,
            client_request_id,
            ..
        } = &action
        else {
            unreachable!()
        };
        assert_eq!(view.from_account_id.as_ptr(), from_account_id.as_ptr());
        assert_eq!(view.to_account_id.as_ptr(), to_account_id.as_ptr());
        for (borrowed, source) in [
            (view.asset_id, asset_id.as_deref()),
            (view.memo, memo.as_deref()),
            (view.chain_id, chain_id.as_deref()),
            (view.network_id, network_id.as_deref()),
            (view.tx_type, tx_type.as_deref()),
            (view.fee_asset_id, fee_asset_id.as_deref()),
            (
                view.application_payload_hash,
                application_payload_hash.as_deref(),
            ),
            (view.client_request_id, client_request_id.as_deref()),
        ] {
            assert_eq!(borrowed, source);
            assert_eq!(borrowed.unwrap().as_ptr(), source.unwrap().as_ptr());
        }
        assert_eq!(
            view.signature_prefix(),
            MAIN_TOKEN_TRANSFER_AUTH_SIGNATURE_V2_PREFIX
        );
        assert_eq!(view.amount, 7);
        assert_eq!(view.nonce, 3);
        assert_eq!(view.tx_version, Some(2));
        assert_eq!(view.valid_until_unix_ms, Some(500));
        assert_eq!(view.max_fee, Some(2));
    }
}
