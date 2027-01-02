use super::*;
use ed25519_dalek::{Signature, VerifyingKey};
use std::net::TcpStream;

pub(super) fn build_effect_request(
    obligation: &QualifiedEffectObligationV1,
    contract: &FormalEffectReceiverContractV1,
    contract_digest: &str,
    sender: &SigningKey,
) -> Result<SignedEffectRequestV1, String> {
    let delivery_key = delivery_identity_key(&obligation.identity)?;
    let effect_request_digest = stable_effect_request_digest(obligation, contract_digest)?;
    let body = EffectRequestBodyV1 {
        schema_version: 1,
        receiver_id: contract.receiver_id.clone(),
        contract_digest: contract_digest.to_owned(),
        operation: "deliver".into(),
        identity: obligation.identity.clone(),
        target_id: obligation.target_id.clone(),
        delivery_key,
        payload_digest: obligation.payload_digest.clone(),
        effect_request_digest,
        intent: Some(obligation.intent.clone()),
        committed_at: Some(obligation.committed_at.clone()),
    };
    sign_request(body, sender)
}

/// Stable receiver idempotency identity. It survives a different qualified
/// head, sidecar loss, and an authorized predecessor/successor sender change.
pub(super) fn stable_effect_request_digest(
    obligation: &QualifiedEffectObligationV1,
    contract_digest: &str,
) -> Result<String, String> {
    stable_effect_request_digest_fields(
        &obligation.identity,
        &obligation.intent,
        &obligation.payload_digest,
        &obligation.target_id,
        contract_digest,
    )
}

pub(super) fn stable_effect_request_digest_fields(
    identity: &ExternalEffectIdentityV1,
    intent: &oasis7_runtime::EffectIntent,
    payload_digest: &str,
    target_id: &str,
    contract_digest: &str,
) -> Result<String, String> {
    let bytes = serde_cbor::to_vec(&(
        EFFECT_REQUEST_DOMAIN,
        identity,
        intent,
        payload_digest,
        target_id,
        contract_digest,
    ))
    .map_err(|error| format!("encode stable effect request digest failed: {error}"))?;
    Ok(hex::encode(blake3::hash(&bytes).as_bytes()))
}

/// Per-RPC reply correlation digest. Unlike the stable effect identity, this
/// intentionally binds the current operation, provenance and sender key.
pub(super) fn request_digest(
    body: &EffectRequestBodyV1,
    sender_public_key_hex: &str,
) -> Result<String, String> {
    let bytes = serde_cbor::to_vec(&(
        REQUEST_DOMAIN,
        body.schema_version,
        &body.receiver_id,
        &body.contract_digest,
        &body.operation,
        &body.identity,
        &body.target_id,
        &body.delivery_key,
        &body.payload_digest,
        &body.effect_request_digest,
        &body.intent,
        &body.committed_at,
        sender_public_key_hex,
    ))
    .map_err(|error| format!("encode effect request digest failed: {error}"))?;
    Ok(hex::encode(blake3::hash(&bytes).as_bytes()))
}

pub(super) fn sign_request(
    body: EffectRequestBodyV1,
    sender: &SigningKey,
) -> Result<SignedEffectRequestV1, String> {
    let bytes = serde_cbor::to_vec(&(REQUEST_DOMAIN, &body))
        .map_err(|error| format!("encode signed effect request failed: {error}"))?;
    Ok(SignedEffectRequestV1 {
        body,
        sender_public_key_hex: hex::encode(sender.verifying_key().to_bytes()),
        signature_hex: hex::encode(sender.sign(&bytes).to_bytes()),
    })
}

pub(super) fn verify_response<'a>(
    contract: &FormalEffectReceiverContractV1,
    signed: &'a SignedEffectResponseV1,
    expected_identity: &ExternalEffectIdentityV1,
    expected_operation: &str,
    expected_response_to: &str,
    expected_effect_request_digest: &str,
) -> Result<&'a EffectResponseBodyV1, String> {
    if signed.body.schema_version != 1
        || signed.body.receiver_id != contract.receiver_id
        || signed.body.contract_digest != contract.canonical_digest()?
        || signed.body.operation != expected_operation
        || signed.body.response_to_digest != expected_response_to
        || signed.body.effect_request_digest != expected_effect_request_digest
        || &signed.body.identity != expected_identity
    {
        return Err("signed effect response does not match request identity".into());
    }
    let signature_bytes = serde_cbor::to_vec(&(RESPONSE_DOMAIN, &signed.body))
        .map_err(|error| format!("encode signed effect response failed: {error}"))?;
    let signature = decode_signature(&signed.signature_hex)?;
    decode_verifying_key(&contract.receiver_public_key_hex)?
        .verify_strict(&signature_bytes, &signature)
        .map_err(|_| "effect receiver signature invalid".to_owned())?;
    Ok(&signed.body)
}

pub(super) fn decode_bounded_reply(raw: &[u8]) -> Result<SignedEffectResponseV1, String> {
    if raw.is_empty() || raw.len() > MAX_SIGNED_REPLY_BYTES {
        return Err("signed effect response is empty or exceeds bound".into());
    }
    serde_cbor::from_slice(raw).map_err(|error| format!("decode signed effect response: {error}"))
}

pub(super) fn http_post_cbor<T: Serialize>(
    contract: &FormalEffectReceiverContractV1,
    path: &str,
    value: &T,
    max_body_bytes: usize,
) -> Result<Vec<u8>, String> {
    let body = encode_bounded_body(value, max_body_bytes)?;
    http_post_bytes(contract, path, &body)
}

pub(super) fn encode_bounded_body<T: Serialize>(
    value: &T,
    max_body_bytes: usize,
) -> Result<Vec<u8>, String> {
    let body = serde_cbor::to_vec(value)
        .map_err(|error| format!("encode effect HTTP request failed: {error}"))?;
    if body.is_empty() || body.len() > max_body_bytes || body.len() > MAX_HTTP_BODY_BYTES {
        return Err("effect HTTP request exceeds body bound".into());
    }
    Ok(body)
}

pub(super) fn http_post_bytes(
    contract: &FormalEffectReceiverContractV1,
    path: &str,
    body: &[u8],
) -> Result<Vec<u8>, String> {
    if !contract.address.ip().is_loopback() {
        return Err("effect transport refuses a non-loopback receiver".into());
    }
    if body.is_empty() || body.len() > MAX_HTTP_BODY_BYTES {
        return Err("effect HTTP request exceeds body bound".into());
    }
    let timeout = Duration::from_millis(contract.timeout_ms);
    let deadline = Instant::now() + timeout;
    let mut stream = TcpStream::connect_timeout(&contract.address, timeout)
        .map_err(|error| format!("connect effect receiver failed: {error}"))?;
    let header = format!(
        "POST {path} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/cbor\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        contract.address,
        body.len()
    );
    write_all_before(&mut stream, header.as_bytes(), deadline)?;
    write_all_before(&mut stream, body, deadline)?;
    read_http_response(&mut stream, deadline)
}

pub(super) fn read_http_response(
    stream: &mut TcpStream,
    deadline: Instant,
) -> Result<Vec<u8>, String> {
    let mut header = Vec::with_capacity(1024);
    let mut byte = [0u8; 1];
    loop {
        if header.len() >= MAX_HTTP_HEADER_BYTES {
            return Err("effect HTTP response headers exceed bound".into());
        }
        read_exact_before(stream, &mut byte, deadline)
            .map_err(|error| format!("read effect HTTP response headers failed: {error}"))?;
        header.push(byte[0]);
        if header.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    let header_text =
        std::str::from_utf8(&header).map_err(|_| "effect HTTP response headers are not ASCII")?;
    let mut lines = header_text.split("\r\n");
    let status = lines.next().ok_or("effect HTTP response status missing")?;
    if status != "HTTP/1.1 200 OK" && status != "HTTP/1.0 200 OK" {
        return Err("effect HTTP receiver returned a non-success status".into());
    }
    let mut content_length = None;
    let mut transfer_encoding = false;
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let (name, value) = line
            .split_once(':')
            .ok_or("malformed effect HTTP response header")?;
        if name.eq_ignore_ascii_case("content-length") {
            if content_length.is_some() {
                return Err("duplicate effect HTTP Content-Length".into());
            }
            content_length = Some(
                value
                    .trim()
                    .parse::<usize>()
                    .map_err(|_| "invalid effect HTTP Content-Length")?,
            );
        } else if name.eq_ignore_ascii_case("transfer-encoding") {
            transfer_encoding = true;
        }
    }
    if transfer_encoding {
        return Err("chunked effect HTTP responses are unsupported".into());
    }
    let length = content_length.ok_or("effect HTTP Content-Length is required")?;
    if length == 0 || length > MAX_SIGNED_REPLY_BYTES || length > MAX_HTTP_BODY_BYTES {
        return Err("effect HTTP response body exceeds bound".into());
    }
    let mut body = vec![0u8; length];
    read_exact_before(stream, &mut body, deadline)
        .map_err(|error| format!("read effect HTTP response body failed: {error}"))?;
    Ok(body)
}

pub(super) fn write_all_before(
    stream: &mut TcpStream,
    mut bytes: &[u8],
    deadline: Instant,
) -> Result<(), String> {
    while !bytes.is_empty() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err("effect receiver operation deadline expired while writing".into());
        }
        stream
            .set_write_timeout(Some(remaining))
            .map_err(|error| format!("configure effect write deadline failed: {error}"))?;
        let written = stream
            .write(bytes)
            .map_err(|error| format!("write effect receiver request failed: {error}"))?;
        if written == 0 {
            return Err("effect receiver closed while writing".into());
        }
        bytes = &bytes[written..];
    }
    Ok(())
}

pub(super) fn read_exact_before(
    stream: &mut TcpStream,
    mut bytes: &mut [u8],
    deadline: Instant,
) -> Result<(), String> {
    while !bytes.is_empty() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err("effect receiver operation deadline expired while reading".into());
        }
        stream
            .set_read_timeout(Some(remaining))
            .map_err(|error| format!("configure effect read deadline failed: {error}"))?;
        let read = stream
            .read(bytes)
            .map_err(|error| format!("read effect receiver response failed: {error}"))?;
        if read == 0 {
            return Err("effect receiver closed before response completed".into());
        }
        bytes = &mut bytes[read..];
    }
    Ok(())
}

pub(super) fn decode_verifying_key(hex_value: &str) -> Result<VerifyingKey, String> {
    if hex_value.len() != 64 || !hex_value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("effect receiver contract public key must be 32-byte hex".into());
    }
    let bytes: [u8; 32] = hex::decode(hex_value)
        .map_err(|_| "invalid effect receiver contract public key")?
        .try_into()
        .map_err(|_| "invalid effect receiver contract public key length")?;
    if hex::encode(bytes) != hex_value {
        return Err("effect receiver public keys must use lowercase canonical hex".into());
    }
    let key = VerifyingKey::from_bytes(&bytes)
        .map_err(|_| "invalid effect receiver Ed25519 key".to_owned())?;
    if key.is_weak() {
        return Err("weak effect receiver Ed25519 key".into());
    }
    Ok(key)
}

pub(super) fn decode_signature(hex_value: &str) -> Result<Signature, String> {
    if hex_value.len() != 128 || !hex_value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("effect receiver signature must be 64-byte hex".into());
    }
    let bytes: [u8; 64] = hex::decode(hex_value)
        .map_err(|_| "invalid effect receiver signature")?
        .try_into()
        .map_err(|_| "invalid effect receiver signature length")?;
    if hex::encode(bytes) != hex_value {
        return Err("effect receiver signatures must use lowercase canonical hex".into());
    }
    Ok(Signature::from_bytes(&bytes))
}

pub(super) fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_ID_BYTES
        && value.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"._-".contains(&byte)
        })
}
