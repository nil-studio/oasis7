use super::*;
use crate::world_service::{
    SignedReadRequest, WorldIdentity, entry_control::EntryOwnerOperationV1,
    private_goal_read::CurrentGoalRequest,
};
#[test]
fn resource_basis_decimal_wire_is_exact_and_closed() {
    for value in [i64::MIN, -9007199254740993, 0, 9007199254740993, i64::MAX] {
        let bytes = serde_json::to_vec(&ResourceDecimalI64V1(value)).unwrap();
        assert_eq!(
            serde_json::from_slice::<ResourceDecimalI64V1>(&bytes)
                .unwrap()
                .0,
            value
        );
        assert_eq!(bytes, format!("\"{value}\"").as_bytes());
    }
    for bad in [
        "0",
        "-1",
        "1.5",
        "\"-0\"",
        "\"+1\"",
        "\"01\"",
        "\"9223372036854775808\"",
        "\"-9223372036854775809\"",
    ] {
        assert_resource_basis_err(
            serde_json::from_str::<ResourceDecimalI64V1>(bad),
            &format!("case {bad}"),
        );
    }
    let good = r#"{"kind":"transfer","from":{"kind":"agent","agent_id":"a"},"to":{"kind":"world"},"material":"iron_ore","amount":"9007199254740993","distance_km":"0","priority":"standard","routing":{"kind":"direct"}}"#;
    let selection: ResourceBasisSelectionV1 = serde_json::from_str(good).unwrap();
    selection.validate().unwrap();
    assert_resource_basis_err(
        serde_json::from_str::<ResourceBasisSelectionV1>(&good.replace(
            "\"amount\":\"9007199254740993\"",
            "\"amount\":9007199254740993",
        )),
        "serde_json::from_str::<ResourceBasisSelectionV1>(&good.replace( \"\\\"amoun",
    );
    assert_resource_basis_err(
        serde_json::from_str::<ResourceBasisSelectionV1>(&good.replace(
            "\"amount\":\"9007199254740993\"",
            "\"amount\":\"1\",\"amount\":\"2\"",
        )),
        "serde_json::from_str::<ResourceBasisSelectionV1>(&good.replace( \"\\\"amoun",
    );
    assert_resource_basis_err(
        serde_json::from_str::<ResourceBasisSelectionV1>(
            &good.replace("\"material\":", "\"verified\":true,\"material\":"),
        ),
        "serde_json::from_str::<ResourceBasisSelectionV1>( &good.replace(\"\\\"mater",
    );
    assert_resource_basis_err(
        serde_json::from_str::<ResourceBasisSelectionV1>(
            &good.replace("\"agent\",\"agent_id\":\"a\"", "\"world\""),
        )
        .unwrap()
        .validate(),
        "serde_json::from_str::<ResourceBasisSelectionV1>( &good.replace(\"\\\"agent",
    );
}
#[test]
fn resource_basis_legacy_read_goal_bytes_have_no_v2_fields() {
    let legacy = EntryOwnerOperationV1::ReadGoal(SignedReadRequest {
        request: CurrentGoalRequest {
            schema_revision: 1,
            world: WorldIdentity {
                world_id: "w".into(),
                genesis_digest: "g".into(),
            },
            agent_id: "a".into(),
            task_id: "t".into(),
        },
        subject_public_key: "k".into(),
        signature_hex: "s".into(),
    });
    let bytes = serde_json::to_string(&legacy).unwrap();
    assert_eq!(
        bytes,
        r#"{"kind":"read_goal","request":{"request":{"schema_revision":1,"world":{"world_id":"w","genesis_digest":"g"},"agent_id":"a","task_id":"t"},"subject_public_key":"k","signature_hex":"s"}}"#
    );
}
#[test]
fn resource_basis_nullable_maps_are_required_and_reject_duplicate_keys() {
    let base = r#"{"payer_agent_id":"a","profile_key":"f","profile_revision":"1","electricity_amount":"1","mode":"start_only_sink","material_ledger":null,"electricity_before":null,"electricity_after":null,"material_balances_before":{"ore":"1"},"material_balances_after":null}"#;
    assert!(serde_json::from_str::<ResourceBuildPowerV1>(base).is_ok());
    assert_resource_basis_err(
        serde_json::from_str::<ResourceBuildPowerV1>(
            &base.replace("\"ore\":\"1\"", "\"ore\":\"1\",\"ore\":\"2\""),
        ),
        "serde_json::from_str::<ResourceBuildPowerV1>( &base.replace(\"\\\"ore\\\":\\\"1",
    );
    assert_resource_basis_err(
        serde_json::from_str::<ResourceBuildPowerV1>(
            &base.replace(",\"material_balances_after\":null", ""),
        ),
        "serde_json::from_str::<ResourceBuildPowerV1>( &base.replace(\",\\\"material",
    );
}
#[test]
fn resource_basis_final_native_envelope_is_measured_exactly() {
    let sample = SignedResourceResponseV1 {
        request_digest: "ab".repeat(32),
        payload: "x".to_owned(),
        signature_hex: "cd".repeat(64),
    };
    let overhead = encode_native_resource_envelope(sample.clone())
        .unwrap()
        .len()
        - 1;
    let mut exact = sample.clone();
    exact.payload = "x".repeat(MAX_RESOURCE_ENVELOPE_BYTES - overhead);
    assert_eq!(
        encode_native_resource_envelope(exact.clone())
            .unwrap()
            .len(),
        MAX_RESOURCE_ENVELOPE_BYTES
    );
    exact.payload.push('x');
    assert_resource_basis_err(
        encode_native_resource_envelope(exact),
        "encode_native_resource_envelope(exact)",
    );
    // Escapes are measured after the real serializer, not counted as input bytes.
    let escaped = SignedResourceResponseV1 {
        payload: "\"".repeat(MAX_RESOURCE_ENVELOPE_BYTES / 2),
        ..sample
    };
    assert_resource_basis_err(
        encode_native_resource_envelope(escaped),
        "encode_native_resource_envelope(escaped)",
    );
}

fn assert_resource_basis_err<T, E: std::fmt::Debug>(
    result: std::result::Result<T, E>,
    context: &str,
) {
    let Err(err) = result else {
        panic!("expected resource basis rejection ({context}), got Ok");
    };
    assert!(
        !format!("{err:?}").is_empty(),
        "{context}: empty error debug"
    );
}

#[test]
fn resource_basis_selection_accepts_progression_factories_and_mining_recipes() {
    for kind in [
        "factory.smelter.mk1",
        "factory.assembler.mk1",
        "factory.miner.mk1",
        "factory.power.radiation.mk1",
        "factory.power.thermal.mk1",
    ] {
        ResourceBasisSelectionV1::Build {
            site: "site-alpha".into(),
            factory: format!("instance-{kind}"),
            factory_kind: kind.into(),
        }
        .validate()
        .unwrap_or_else(|e| panic!("{kind} must validate: {e}"));
    }
    assert!(
        ResourceBasisSelectionV1::Build {
            site: "site-alpha".into(),
            factory: "unknown-factory".into(),
            factory_kind: "factory.unknown.mk9".into(),
        }
        .validate()
        .is_err()
    );

    for recipe in [
        "recipe.smelter.iron_ingot",
        "recipe.miner.extract_iron_ore",
        "recipe.miner.extract_copper_ore",
        "recipe.miner.extract_carbon_fuel",
    ] {
        ResourceBasisSelectionV1::Schedule {
            factory: "miner-1".into(),
            recipe: recipe.into(),
            batches: 2,
        }
        .validate()
        .unwrap_or_else(|e| panic!("{recipe} must validate: {e}"));
    }
    assert!(
        ResourceBasisSelectionV1::Schedule {
            factory: "miner-1".into(),
            recipe: "recipe.miner.extract_unobtanium".into(),
            batches: 1,
        }
        .validate()
        .is_err()
    );
}
