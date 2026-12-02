use super::*;
use crate::world_service::{
    private_goal::verify_owner_signature_strict, sign_read_request, signing_bytes,
};
#[test]
fn node_bigint_vector_preserves_numeric_cbor_and_the_existing_signature() {
    let vector: serde_json::Value = serde_json::from_str(include_str!(
        "../../../fixtures/orthogonal-control/authority-nonce-v1.json"
    ))
    .unwrap();
    let request: AuthorityRequest = serde_json::from_value(vector["request"].clone()).unwrap();
    assert_eq!(request.nonce.get(), u64::MAX);
    let path = crate::orthogonal_response::ControlKind::Authority.path();
    let image = signing_bytes(path, &request).unwrap();
    assert_eq!(
        hex::encode(&image),
        vector["canonical_hex"].as_str().unwrap()
    );
    let signed = sign_read_request(path, request, &hex::encode([7; 32])).unwrap();
    assert_eq!(
        signed.signature_hex,
        vector["signature_hex"].as_str().unwrap()
    );
    verify_owner_signature_strict(
        path,
        &signed.request,
        &signed.subject_public_key,
        &signed.signature_hex,
    )
    .unwrap();
    let raw = serde_json::to_vec(&signed).unwrap();
    let decoded = decode_control::<AuthorityRequest>(&raw).unwrap();
    assert_eq!(decoded.request.nonce.get(), u64::MAX);
    for nonce in [
        serde_json::json!(u64::MAX),
        serde_json::json!("01"),
        serde_json::json!("-1"),
        serde_json::json!("18446744073709551616"),
    ] {
        let mut changed = serde_json::to_value(&signed).unwrap();
        changed["request"]["nonce"] = nonce;
        assert!(
            decode_control::<AuthorityRequest>(&serde_json::to_vec(&changed).unwrap()).is_err()
        );
    }
    let text = String::from_utf8(raw).unwrap();
    let duplicate = text.replacen("\"nonce\":", "\"nonce\":\"1\",\"nonce\":", 1);
    assert!(decode_control::<AuthorityRequest>(duplicate.as_bytes()).is_err());
    let mut changed = serde_json::to_value(&signed).unwrap();
    changed["extra"] = true.into();
    assert!(decode_control::<AuthorityRequest>(&serde_json::to_vec(&changed).unwrap()).is_err());
    changed.as_object_mut().unwrap().remove("extra");
    changed["request"]["extra"] = true.into();
    assert!(decode_control::<AuthorityRequest>(&serde_json::to_vec(&changed).unwrap()).is_err());
    assert!(decode_control::<AuthorityRequest>(&vec![b' '; 4097]).is_err());
}
