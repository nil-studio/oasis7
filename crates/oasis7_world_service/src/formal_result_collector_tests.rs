//! Exercise both callers with the same signed bytes and the same World cut.
use super::{World, WorldServicePayloadV1, outcome_agent_id, public};
use crate::gameplay::{authenticated_action_with_origin, consumed_collect_data_nonce};
use oasis7_proto::player_auth::sign_collect_data_auth_proof;
use oasis7_proto::viewer::{CollectDataCommand, CollectDataRequest};
use oasis7_runtime::Action;

fn signed_command() -> CollectDataCommand {
    let key = public(7);
    let mut command = CollectDataCommand::Submit {
        request: CollectDataRequest {
            electricity_cost: 7,
            data_amount: 11,
            player_id: "owner".into(),
            public_key: Some(key.clone()),
            auth: None,
        },
    };
    let proof = sign_collect_data_auth_proof(&command, 19, &key, &hex::encode([7; 32])).unwrap();
    let CollectDataCommand::Submit { request } = &mut command else {
        unreachable!()
    };
    request.auth = Some(proof);
    command
}

fn fixture(claims: &[(&str, &str, u8)]) -> World {
    let mut state = World::new().state().clone();
    for &(agent, player, signer) in claims {
        state.starter_oc_claims.insert(
            agent.into(),
            serde_json::from_value(serde_json::json!({
                "agent_id": agent, "player_id": player, "public_key": public(signer),
                "amount": 1, "claimed_at": 0, "source_treasury_bucket_id": null,
            }))
            .unwrap(),
        );
    }
    World::new_with_state(state)
}

fn ordinary(world: &World, bytes: &[u8]) -> Result<String, String> {
    let (action, origin) = authenticated_action_with_origin(world, bytes, |_| {
        panic!("CollectData must use its own signed command")
    })?;
    assert!(origin.is_none());
    let Action::CollectDataAuthenticated {
        collector_agent_id,
        player_id,
        public_key,
        nonce,
        electricity_cost,
        data_amount,
        ..
    } = action
    else {
        panic!("unexpected collection action")
    };
    assert_eq!(player_id, "owner");
    assert_eq!(public_key, public(7));
    assert_eq!((nonce, electricity_cost, data_amount), (19, 7, 11));
    Ok(collector_agent_id)
}

fn formal(world: &World, bytes: &[u8]) -> Result<String, String> {
    outcome_agent_id(world, &WorldServicePayloadV1::GameplayJson(bytes.to_vec()))
}

#[test]
fn distinct_claims_for_another_player_or_key_do_not_shadow_the_verified_pair() {
    let bytes = serde_json::to_vec(&signed_command()).unwrap();
    let world = fixture(&[("a", "other", 7), ("b", "owner", 7), ("c", "owner", 8)]);
    for _ in 0..2 {
        assert_eq!(ordinary(&world, &bytes).unwrap(), "b");
        assert_eq!(formal(&world, &bytes).unwrap(), "b");
        assert!(!consumed_collect_data_nonce(&world, &bytes).unwrap());
    }
}

#[test]
fn missing_and_duplicate_claims_keep_each_callers_error_contract() {
    let bytes = serde_json::to_vec(&signed_command()).unwrap();
    for world in [
        fixture(&[]),
        fixture(&[("a", "other", 7), ("b", "owner", 8)]),
    ] {
        assert_eq!(
            ordinary(&world, &bytes).unwrap_err(),
            "canonical Agent owner claim unavailable"
        );
        assert_eq!(
            formal(&world, &bytes).unwrap_err(),
            "formal result CollectData owner Agent claim is unavailable"
        );
    }
    let world = fixture(&[("a", "owner", 7), ("b", "owner", 7)]);
    assert_eq!(
        ordinary(&world, &bytes).unwrap_err(),
        "ambiguous Agent owner claim"
    );
    assert_eq!(
        formal(&world, &bytes).unwrap_err(),
        "formal result CollectData owner Agent claim is ambiguous"
    );
}

#[test]
fn neither_caller_can_use_a_matching_claim_in_place_of_a_valid_signature() {
    let world = fixture(&[("a", "owner", 7)]);
    let mut command = signed_command();
    let CollectDataCommand::Submit { request } = &mut command else {
        unreachable!()
    };
    request.data_amount += 1;
    let proof = request.auth.clone().unwrap();
    let expected =
        oasis7_proto::player_auth::verify_collect_data_auth_proof(&command, &proof).unwrap_err();
    let bytes = serde_json::to_vec(&command).unwrap();
    assert_eq!(ordinary(&world, &bytes).unwrap_err(), expected);
    assert_eq!(formal(&world, &bytes).unwrap_err(), expected);

    let CollectDataCommand::Submit { request } = &mut command else {
        unreachable!()
    };
    request.auth = None;
    let bytes = serde_json::to_vec(&command).unwrap();
    assert_eq!(
        ordinary(&world, &bytes).unwrap_err(),
        "missing collect_data signature"
    );
    assert_eq!(
        formal(&world, &bytes).unwrap_err(),
        "formal result CollectData request has no verified owner proof"
    );
}

#[test]
fn consumed_nonce_does_not_supply_a_missing_collector() {
    let mut state = World::new().state().clone();
    state
        .authenticated_collect_data_last_nonces
        .entry("owner".into())
        .or_default()
        .insert(public(7), 19);
    let world = World::new_with_state(state);
    let bytes = serde_json::to_vec(&signed_command()).unwrap();
    assert!(consumed_collect_data_nonce(&world, &bytes).unwrap());
    assert_eq!(
        formal(&world, &bytes).unwrap_err(),
        "formal result CollectData owner Agent claim is unavailable"
    );
}
