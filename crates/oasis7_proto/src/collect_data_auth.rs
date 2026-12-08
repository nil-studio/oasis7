use ed25519_dalek::{Signer, SigningKey};
use serde::Serialize;

pub const COLLECT_DATA_PREFLIGHT_OPERATION: &str = "collect_data_preflight";
pub const COLLECT_DATA_SUBMIT_OPERATION: &str = "collect_data_submit";
const AUTH_PAYLOAD_VERSION: u8 = 1;
const AUTH_SIGNATURE_PREFIX: &str = "awviewauth:v1:";

#[derive(Serialize)]
struct SigningEnvelope<'a> {
    version: u8,
    payload: CollectDataSigningPayload<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    actor: Option<&'a str>,
}

#[derive(Serialize)]
struct CollectDataSigningPayload<'a> {
    operation: &'a str,
    electricity_cost: i64,
    data_amount: i64,
    player_id: &'a str,
    public_key: &'a str,
    nonce: u64,
}

pub fn encode_authorization_payload(
    operation: &str,
    electricity_cost: i64,
    data_amount: i64,
    player_id: &str,
    public_key: &str,
    nonce: u64,
) -> Result<Vec<u8>, String> {
    let mut phase =
        crate::player_auth::work::Phase::new(&oasis7_wasm_abi::LegacyCapabilityCanonicalWorkV1)
            .map_err(crate::player_auth::work::legacy_error)?;
    encode_authorization_payload_in_phase_v1(
        operation,
        electricity_cost,
        data_amount,
        player_id,
        public_key,
        nonce,
        &mut phase,
    )
    .map_err(crate::player_auth::work::legacy_error)
}

pub fn sign_authorization(
    operation: &str,
    electricity_cost: i64,
    data_amount: i64,
    player_id: &str,
    public_key: &str,
    nonce: u64,
    private_key_hex: &str,
) -> Result<String, String> {
    let private_key = decode_hex_array::<32>(private_key_hex, "collect_data private key")?;
    let signing_key = SigningKey::from_bytes(&private_key);
    if hex::encode(signing_key.verifying_key().to_bytes()) != public_key {
        return Err("collect_data public key does not match private key".to_string());
    }
    let payload = encode_authorization_payload(
        operation,
        electricity_cost,
        data_amount,
        player_id,
        public_key,
        nonce,
    )?;
    Ok(format!(
        "{AUTH_SIGNATURE_PREFIX}{}",
        hex::encode(signing_key.sign(payload.as_slice()).to_bytes())
    ))
}

pub fn verify_authorization(
    operation: &str,
    electricity_cost: i64,
    data_amount: i64,
    player_id: &str,
    public_key: &str,
    nonce: u64,
    signature: &str,
) -> Result<(), String> {
    verify_authorization_with_work_v1(
        CollectDataAuthorizationV1 {
            operation,
            electricity_cost,
            data_amount,
            player_id,
            public_key,
            nonce,
            signature,
        },
        &oasis7_wasm_abi::LegacyCapabilityCanonicalWorkV1,
    )
    .map_err(crate::player_auth::work::legacy_error)
}

/// Original signed fields of a Data collection request.
#[derive(Clone, Copy, Debug)]
pub struct CollectDataAuthorizationV1<'a> {
    pub operation: &'a str,
    pub electricity_cost: i64,
    pub data_amount: i64,
    pub player_id: &'a str,
    pub public_key: &'a str,
    pub nonce: u64,
    pub signature: &'a str,
}

/// Verify the original signature with the caller's bounded work and memory
/// source. The caller supplies authoritative ownership and replay checks.
pub fn verify_authorization_with_work_v1<A: oasis7_wasm_abi::CapabilityCanonicalWorkV1>(
    request: CollectDataAuthorizationV1<'_>,
    source: &A,
) -> Result<(), crate::player_auth::work::PlayerAuthWorkErrorV1<A::Charge>> {
    let mut phase = crate::player_auth::work::Phase::new(source)?;
    verify_authorization_in_phase_v1(
        request.operation,
        request.electricity_cost,
        request.data_amount,
        request.player_id,
        request.public_key,
        request.nonce,
        request.signature,
        &mut phase,
    )
}

fn decode_hex_array<const N: usize>(raw: &str, label: &str) -> Result<[u8; N], String> {
    let bytes = hex::decode(raw).map_err(|err| format!("decode {label} failed: {err}"))?;
    if bytes.len() != N {
        return Err(format!(
            "{label} length mismatch: expected {N} bytes, got {}",
            bytes.len()
        ));
    }
    let mut fixed = [0; N];
    fixed.copy_from_slice(bytes.as_slice());
    Ok(fixed)
}

pub(crate) fn encode_authorization_payload_in_phase_v1<
    A: oasis7_wasm_abi::CapabilityCanonicalWorkV1,
>(
    operation: &str,
    electricity_cost: i64,
    data_amount: i64,
    player_id: &str,
    public_key: &str,
    nonce: u64,
    phase: &mut crate::player_auth::work::Phase<'_, A>,
) -> Result<Vec<u8>, crate::player_auth::work::PlayerAuthWorkErrorV1<A::Charge>> {
    crate::player_auth::work::encode_in_phase(
        &SigningEnvelope {
            version: AUTH_PAYLOAD_VERSION,
            payload: CollectDataSigningPayload {
                operation,
                electricity_cost,
                data_amount,
                player_id,
                public_key,
                nonce,
            },
            actor: None,
        },
        phase,
    )
}
#[allow(
    clippy::too_many_arguments,
    reason = "Preserve the seven original authorization arguments plus the caller's existing work phase."
)]
pub(crate) fn verify_authorization_in_phase_v1<A: oasis7_wasm_abi::CapabilityCanonicalWorkV1>(
    operation: &str,
    electricity_cost: i64,
    data_amount: i64,
    player_id: &str,
    public_key: &str,
    nonce: u64,
    signature: &str,
    phase: &mut crate::player_auth::work::Phase<'_, A>,
) -> Result<(), crate::player_auth::work::PlayerAuthWorkErrorV1<A::Charge>> {
    let public = phase.decode::<32>(public_key, "collect_data public key")?;
    let Some(signature) = signature.strip_prefix(AUTH_SIGNATURE_PREFIX) else {
        return phase.fail("auth signature is not awviewauth:v1");
    };
    let signature = phase.decode::<64>(signature, "collect_data signature")?;
    let public_text = phase.hex(&public)?;
    let payload = encode_authorization_payload_in_phase_v1(
        operation,
        electricity_cost,
        data_amount,
        player_id,
        &public_text,
        nonce,
        phase,
    )?;
    phase.verify_bytes(&public, &signature, &payload)
}
