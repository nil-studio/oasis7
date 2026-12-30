use super::*;

pub(super) fn signed_test_outcome(
    receiver: &SigningKey,
    contract: &FormalEffectReceiverContractV1,
    (operation, response_to_digest, effect_request_digest): (&str, String, String),
    identity: ExternalEffectIdentityV1,
    outcome: EffectResponseOutcomeV1,
) -> SignedEffectResponseV1 {
    sign_test_response(
        receiver,
        EffectResponseBodyV1 {
            schema_version: 1,
            receiver_id: contract.receiver_id.clone(),
            contract_digest: contract.canonical_digest().unwrap(),
            operation: operation.into(),
            response_to_digest,
            effect_request_digest,
            identity,
            outcome,
        },
    )
}

pub(super) fn verify_test_request(
    request: &SignedEffectRequestV1,
    contract: &FormalEffectReceiverContractV1,
    contract_digest: &str,
) {
    assert!(
        contract
            .authorized_sender_public_keys_hex
            .contains(&request.sender_public_key_hex)
    );
    assert_eq!(request.body.receiver_id, contract.receiver_id);
    assert_eq!(request.body.contract_digest, contract_digest);
    assert_eq!(
        request.body.delivery_key,
        delivery_identity_key(&request.body.identity).unwrap()
    );
    if request.body.operation == "deliver" {
        assert_eq!(
            request.body.effect_request_digest,
            stable_effect_request_digest_fields(
                &request.body.identity,
                request.body.intent.as_ref().unwrap(),
                &request.body.payload_digest,
                &request.body.target_id,
                contract_digest,
            )
            .unwrap()
        );
    } else {
        assert_eq!(request.body.operation, "query");
        assert!(valid_digest(&request.body.effect_request_digest));
        assert!(valid_digest(
            &request_digest(&request.body, &request.sender_public_key_hex).unwrap()
        ));
    }
    let signature = decode_signature(&request.signature_hex).unwrap();
    let bytes = serde_cbor::to_vec(&(REQUEST_DOMAIN, &request.body)).unwrap();
    decode_verifying_key(&request.sender_public_key_hex)
        .unwrap()
        .verify_strict(&bytes, &signature)
        .unwrap();
}

pub(super) fn sign_test_response(
    receiver: &SigningKey,
    body: EffectResponseBodyV1,
) -> SignedEffectResponseV1 {
    let bytes = serde_cbor::to_vec(&(RESPONSE_DOMAIN, &body)).unwrap();
    SignedEffectResponseV1 {
        body,
        signature_hex: hex::encode(receiver.sign(&bytes).to_bytes()),
    }
}

pub(super) fn read_test_http_request(stream: &mut TcpStream) -> Result<Vec<u8>, String> {
    const MAX_TEST_HEADER: usize = 16 * 1024;
    let mut header = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        if header.len() >= MAX_TEST_HEADER {
            return Err("test receiver request header too large".into());
        }
        stream
            .read_exact(&mut byte)
            .map_err(|error| error.to_string())?;
        header.push(byte[0]);
        if header.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    let text = std::str::from_utf8(&header).map_err(|error| error.to_string())?;
    let length = text
        .split("\r\n")
        .find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())
                .flatten()
        })
        .ok_or("test receiver Content-Length missing")?;
    if length > MAX_HTTP_BODY_BYTES {
        return Err("test receiver body exceeds bound".into());
    }
    let mut body = vec![0; length];
    stream
        .read_exact(&mut body)
        .map_err(|error| error.to_string())?;
    Ok(body)
}

pub(super) fn write_test_http_response(stream: &mut TcpStream, response: &SignedEffectResponseV1) {
    let body = serde_cbor::to_vec(response).unwrap();
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: application/cbor\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .unwrap();
    stream.write_all(&body).unwrap();
    stream.flush().unwrap();
}

pub(super) fn cbor_record_phase_is(bytes: &[u8], expected: &str) -> bool {
    let Ok(CborValue::Map(record)) = serde_cbor::from_slice::<CborValue>(bytes) else {
        return false;
    };
    let Some(CborValue::Map(phase)) = record.get(&CborValue::Text("phase".into())) else {
        return false;
    };
    phase.get(&CborValue::Text("state".into())) == Some(&CborValue::Text(expected.into()))
}

const _: () = {
    let _ = (
        FormalEffectDeliveryStore::replace_terminal_response_for_test,
        super::test_support::LocalEffectReceiverFixture::wait_for_queries,
    );
};
