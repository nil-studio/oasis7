use super::StarterOcClaimState;
use crate::main_token::MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL;
use oasis7_agent_api::game::{DecimalU64, GAME_STARTER_CLAIM_DOMAIN, GameStarterClaimV1};
use oasis7_client_api::legacy_world_service::{
    CanonicalIntentResultV1, WorldServicePayloadV1, derive_correlation,
    validate_canonical_result_fields,
};
use oasis7_client_api::world_service::{
    SubmitIntentRequest, WorldIdentity, request_digest, sign_read_request,
};
use serde_json::{Value, json};

// The client tests use these exact bytes too. Construct the source records from
// independent values rather than parsing the fixture back into the same codec.
#[test]
fn starter_oc_producer_matches_canonical_receipt_corpus() {
    let expected: Vec<Value> = serde_json::from_str(include_str!(
        "../../oasis7_agent_api/src/test_data/starter_oc_receipts_v1.json"
    ))
    .unwrap();
    let amounts = [100_000_000u128, u128::from(u64::MAX) + 1, u128::MAX];
    assert_eq!(expected.len(), amounts.len());
    let world = WorldIdentity {
        world_id: "world".into(),
        genesis_digest: "genesis".into(),
    };
    let signed = sign_read_request(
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
    let correlation = derive_correlation(world, &payload).unwrap();
    let key = request_digest("request-key", &correlation.key).unwrap();
    let request = SubmitIntentRequest {
        contract_version: 1,
        correlation,
        deadline_unix_ms: None,
        signed_payload: payload,
    };
    for (receipt, amount) in expected.iter().zip(amounts) {
        let claim = StarterOcClaimState {
            agent_id: "agent".into(),
            player_id: "owner".into(),
            public_key: Some(
                "d54207da194977dcf46adbfec2bc2e75b52d5a8a42184fedfdc00024f0e3e8da".into(),
            ),
            amount,
            claimed_at: 7,
            source_treasury_bucket_id: Some(MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL.into()),
        };
        let actual = json!({"claim": serde_json::to_value(&claim).unwrap(), "events": []});
        assert_eq!(&actual, receipt, "amount={amount}");
        assert_eq!(
            actual["claim"]["amount"].as_str(),
            Some(amount.to_string().as_str())
        );
        validate_canonical_result_fields(
            &key,
            &CanonicalIntentResultV1 {
                action_id: 1,
                request: request.clone(),
                committed_height: 7,
                rejected: None,
                receipt: actual,
            },
        )
        .unwrap();
    }
}
