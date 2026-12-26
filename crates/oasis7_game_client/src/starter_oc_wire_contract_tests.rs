use super::*;
use oasis7_client_api::legacy_world_service::{
    CanonicalIntentResultV1, WorldServicePayloadV1 as RuntimePayload,
    validate_canonical_result_fields,
};

#[test]
fn canonical_starter_oc_producer_receipts_pass_both_actual_consumers() {
    // The producer uses its real StarterOcClaimState serializer to assert this
    // same corpus. The game client and client API must agree on the original
    // signed request and its positive, canonical receipt amount.
    let receipts: Vec<Value> = serde_json::from_str(include_str!(
        "../../oasis7_agent_api/src/test_data/starter_oc_receipts_v1.json"
    ))
    .unwrap();
    let world = WorldIdentity {
        world_id: "world".into(),
        genesis_digest: "genesis".into(),
    };
    let signed = ws::sign_read_request(
        GAME_STARTER_CLAIM_DOMAIN,
        GameStarterClaimV1 {
            api_rev: 1,
            client_operation_id: "starter-contract".into(),
            world_id: world.world_id.clone(),
            genesis_digest: world.genesis_digest.clone(),
            branch_id: "main".into(),
            reorg_epoch: DecimalU64(0),
            agent_id: "agent".into(),
            owner_binding: "owner".into(),
            owner_generation: DecimalU64(1),
        },
        &hex::encode([21u8; 32]),
    )
    .unwrap();
    let payload = WorldServicePayloadV1::GameStarterClaim(signed);
    let correlation =
        oasis7_client_api::world_service_correlation::derive_correlation(world, &payload).unwrap();
    let key = ws::request_digest("request-key", &correlation.key).unwrap();
    let request = SubmitIntentRequest {
        contract_version: 1,
        correlation,
        deadline_unix_ms: None,
        signed_payload: payload,
    };
    // The native and legacy Runtime profiles share the same starter wire
    // without importing the Runtime or changing the signed request identity.
    let runtime_request: SubmitIntentRequest<RuntimePayload> =
        serde_json::from_value(serde_json::to_value(&request).unwrap()).unwrap();
    assert_eq!(
        ws::signing_bytes(SUBMIT_PATH, &request).unwrap(),
        ws::signing_bytes(SUBMIT_PATH, &runtime_request).unwrap()
    );
    let validate = |receipt: &Value, expected: bool, label: &str| {
        let result = CanonicalIntentResultV1 {
            action_id: 1,
            request: runtime_request.clone(),
            committed_height: 7,
            rejected: None,
            receipt: receipt.clone(),
        };
        assert_eq!(
            validate_canonical_result_fields(&key, &result).is_ok(),
            expected,
            "client API: {label}"
        );
        assert_eq!(
            validate_owner_receipt(&request, 7, receipt).is_ok(),
            expected,
            "game client: {label}"
        );
    };

    assert_eq!(receipts.len(), 3);
    for receipt in &receipts {
        validate(receipt, true, "canonical producer receipt");
    }
    let mut legacy = receipts[0].clone();
    legacy["claim"]["amount"] = json!(u64::MAX);
    validate(&legacy, true, "legacy u64 numeric receipt");

    for bad_amount in [
        json!("0"),
        json!("01"),
        json!(" 1"),
        json!(""),
        json!("-1"),
        json!("340282366920938463463374607431768211456"),
        json!(0),
        json!(-1),
        json!(1.5),
        json!(true),
        Value::Null,
    ] {
        let mut receipt = receipts[0].clone();
        receipt["claim"]["amount"] = bad_amount;
        validate(&receipt, false, "invalid amount");
    }
    for field in ["agent_id", "player_id", "public_key"] {
        let mut receipt = receipts[0].clone();
        receipt["claim"][field] = json!("wrong");
        validate(&receipt, false, field);
    }
}
