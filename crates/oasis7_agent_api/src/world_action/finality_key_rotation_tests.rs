use super::*;
use crate::world_action::{Action, governance_validator_admission_auth_required};
use std::collections::BTreeMap;
fn body() -> FinalityKeyRotationBodyV1 {
    FinalityKeyRotationBodyV1 {
        schema_version: 1,
        authorization: GovernanceAuthorizationV1 {
            schema_version: 1,
            world_id: "w".into(),
            chain_id: "c".into(),
            genesis_digest: "0".repeat(64),
            parent_position: 1,
            parent_record_id: "1".repeat(64),
            parent_state_root: "2".repeat(64),
            policy_digest: "3".repeat(64),
            controller_account_id: "a".into(),
            nonce: 1,
            valid_from_position: 2,
            valid_through_position: 3,
            signatures: BTreeMap::new(),
        },
        rotation_id: "r".into(),
        candidate_id: "c".into(),
        node_id: "n".into(),
        expected_generation: 1,
        old_public_key_hex: "4".repeat(64),
        new_public_key_hex: "5".repeat(64),
        decision_height: 2,
        activation_height: 4,
        target_epoch: 2,
    }
}
fn proof(role: FinalityKeyRotationRoleV1) -> FinalityKeyRotationProofV1 {
    FinalityKeyRotationProofV1 {
        schema_version: 1,
        role,
        signature_hex: "6".repeat(128),
    }
}
fn action(body: FinalityKeyRotationBodyV1) -> Action {
    Action::RotateGovernanceValidatorFinalityKeyV1 {
        controller_account_id: "a".into(),
        body,
        old_key_proof: proof(FinalityKeyRotationRoleV1::OldKeyAuthorization),
        new_key_proof: proof(FinalityKeyRotationRoleV1::NewKeyPossession),
    }
}
// Independent minimal CBOR writer: no serde encoding is used for this vector.
fn uint(out: &mut Vec<u8>, major: u8, value: u64) {
    if value < 24 {
        out.push((major << 5) | value as u8);
    } else if value < 256 {
        out.extend_from_slice(&[(major << 5) | 24, value as u8]);
    } else {
        panic!("vector only uses short lengths");
    }
}
fn text(out: &mut Vec<u8>, value: &str) {
    uint(out, 3, value.len() as u64);
    out.extend_from_slice(value.as_bytes());
}
fn number(out: &mut Vec<u8>, field: &str, value: u64) {
    text(out, field);
    uint(out, 0, value);
}
fn field(out: &mut Vec<u8>, name: &str, value: &str) {
    text(out, name);
    text(out, value);
}
fn independent_body(b: &FinalityKeyRotationBodyV1) -> Vec<u8> {
    let mut o = vec![0xab]; // eleven fields, in the fixed typed map order
    number(&mut o, "schema_version", 1);
    text(&mut o, "authorization");
    o.push(0xad); // thirteen context fields
    let a = &b.authorization;
    number(&mut o, "schema_version", 1);
    field(&mut o, "world_id", &a.world_id);
    field(&mut o, "chain_id", &a.chain_id);
    field(&mut o, "genesis_digest", &a.genesis_digest);
    number(&mut o, "parent_position", a.parent_position);
    field(&mut o, "parent_record_id", &a.parent_record_id);
    field(&mut o, "parent_state_root", &a.parent_state_root);
    field(&mut o, "policy_digest", &a.policy_digest);
    field(&mut o, "controller_account_id", &a.controller_account_id);
    number(&mut o, "nonce", a.nonce);
    number(&mut o, "valid_from_position", a.valid_from_position);
    number(&mut o, "valid_through_position", a.valid_through_position);
    text(&mut o, "signatures");
    o.push(0xa0);
    field(&mut o, "rotation_id", &b.rotation_id);
    field(&mut o, "candidate_id", &b.candidate_id);
    field(&mut o, "node_id", &b.node_id);
    number(&mut o, "expected_generation", b.expected_generation);
    field(&mut o, "old_public_key_hex", &b.old_public_key_hex);
    field(&mut o, "new_public_key_hex", &b.new_public_key_hex);
    number(&mut o, "decision_height", b.decision_height);
    number(&mut o, "activation_height", b.activation_height);
    number(&mut o, "target_epoch", b.target_epoch);
    o
}
#[test]
fn independent_role_framing_and_complete_controller_action() {
    let b = body();
    let encoded = independent_body(&b);
    assert_eq!(serde_cbor::to_vec(&b).unwrap(), encoded);
    assert_eq!(
        FinalityKeyRotationBodyV1::decode_canonical(&encoded).unwrap(),
        b
    );
    for role in [
        FinalityKeyRotationRoleV1::OldKeyAuthorization,
        FinalityKeyRotationRoleV1::NewKeyPossession,
    ] {
        let domain = role.domain().as_bytes();
        let mut expected = Vec::new();
        expected.extend_from_slice(&(domain.len() as u64).to_be_bytes());
        expected.extend_from_slice(domain);
        expected.extend_from_slice(&(encoded.len() as u64).to_be_bytes());
        expected.extend_from_slice(&encoded);
        assert_eq!(b.signing_bytes(role).unwrap(), expected);
    }
    assert_ne!(
        b.signing_bytes(FinalityKeyRotationRoleV1::OldKeyAuthorization)
            .unwrap(),
        b.signing_bytes(FinalityKeyRotationRoleV1::NewKeyPossession)
            .unwrap()
    );
    let mut outer = b.authorization.clone();
    let mut a = action(b.clone());
    assert!(governance_validator_admission_auth_required(&a));
    let original = outer.signing_bytes(&a).unwrap();
    outer.signatures.insert("7".repeat(64), "8".repeat(128));
    assert_eq!(outer.signing_bytes(&a).unwrap(), original);
    if let Action::RotateGovernanceValidatorFinalityKeyV1 {
        ref mut new_key_proof,
        ..
    } = a
    {
        new_key_proof.signature_hex = "9".repeat(128);
    }
    assert_ne!(outer.signing_bytes(&a).unwrap(), original);
    assert_eq!(b.next_generation().unwrap(), 2);
}
#[test]
fn binds_every_outer_context_field_and_rejects_signature_cycle() {
    let b = body();
    let a = action(b.clone());
    let mut changes = Vec::new();
    macro_rules! change {
        ($field:ident, $value:expr) => {{
            let mut c = b.authorization.clone();
            c.$field = $value;
            changes.push(c);
        }};
    }
    change!(schema_version, 2);
    change!(world_id, "other".into());
    change!(chain_id, "other".into());
    change!(genesis_digest, "a".repeat(64));
    change!(parent_position, 2);
    change!(parent_record_id, "b".repeat(64));
    change!(parent_state_root, "c".repeat(64));
    change!(policy_digest, "d".repeat(64));
    change!(controller_account_id, "other".into());
    change!(nonce, 2);
    change!(valid_from_position, 1);
    change!(valid_through_position, 4);
    for outer in changes {
        assert_rotation_contract_err(
            b.validate_authorization(&outer),
            "b.validate_authorization(&outer)",
        );
        assert_rotation_contract_err(outer.signing_bytes(&a), "outer.signing_bytes(&a)");
    }
    let mut cyclic = b;
    cyclic
        .authorization
        .signatures
        .insert("a".repeat(64), "b".repeat(128));
    assert_rotation_contract_err(cyclic.validate(), "cyclic.validate()");
}
#[test]
fn rejects_bad_boundaries_keys_proof_roles_and_noncanonical_wire() {
    let b = body();
    for field in 0..8 {
        let mut bad = b.clone();
        match field {
            0 => bad.schema_version = 2,
            1 => bad.expected_generation = u64::MAX,
            2 => bad.target_epoch = 0,
            3 => bad.new_public_key_hex = bad.old_public_key_hex.clone(),
            4 => bad.old_public_key_hex = "A".repeat(64),
            5 => bad.activation_height += 1,
            6 => bad.decision_height += 1,
            _ => bad.rotation_id = "x".repeat(257),
        }
        assert_rotation_contract_err(bad.validate(), "bad.validate()");
    }
    let mut initial = b.clone();
    initial.expected_generation = 0;
    assert_eq!(initial.next_generation().unwrap(), 1);
    let old = proof(FinalityKeyRotationRoleV1::OldKeyAuthorization);
    assert_rotation_contract_err(
        old.validate_for(&b, FinalityKeyRotationRoleV1::NewKeyPossession),
        "old.validate_for(&b, FinalityKeyRotationRoleV1::NewKeyPossession)",
    );
    let mut upper = old;
    upper.signature_hex = "A".repeat(128);
    assert_rotation_contract_err(
        upper.validate_for(&b, FinalityKeyRotationRoleV1::OldKeyAuthorization),
        "upper .validate_for(&b, FinalityKeyRotationRoleV1::OldKeyAuthorization)",
    );
    let bytes = serde_cbor::to_vec(&b).unwrap();
    let mut trailing = bytes.clone();
    trailing.push(0);
    assert_rotation_contract_err(
        FinalityKeyRotationBodyV1::decode_canonical(&trailing),
        "FinalityKeyRotationBodyV1::decode_canonical(&trailing)",
    );
    let mut noncanonical = bytes; // schema_version=1, represented with an unnecessary extra byte
    let key = b"schema_version";
    let offset = noncanonical
        .windows(key.len())
        .position(|w| w == key)
        .unwrap()
        + key.len();
    assert_eq!(noncanonical[offset], 1);
    noncanonical.insert(offset, 0x18);
    assert_rotation_contract_err(
        FinalityKeyRotationBodyV1::decode_canonical(&noncanonical),
        "FinalityKeyRotationBodyV1::decode_canonical(&noncanonical)",
    );
    assert_rotation_contract_err(
        FinalityKeyRotationBodyV1::decode_canonical(&vec![
            0;
            FINALITY_KEY_ROTATION_MAX_BYTES_V1 + 1
        ]),
        "FinalityKeyRotationBodyV1::decode_canonical(&vec![ 0; FINALITY_KEY_ROTAT",
    );
    let raw = serde_json::to_string(&b).unwrap();
    let duplicated = raw.replacen(
        "\"rotation_id\":\"r\"",
        "\"rotation_id\":\"r\",\"rotation_id\":\"other\"",
        1,
    );
    assert_rotation_contract_err(
        serde_json::from_str::<FinalityKeyRotationBodyV1>(&duplicated),
        "serde_json::from_str::<FinalityKeyRotationBodyV1>(&duplicated)",
    );
}

#[test]
fn rotation_action_json_and_cbor_preserve_four_fields_and_appended_tag() {
    let action = Action::RotateGovernanceValidatorFinalityKeyV1 {
        controller_account_id: "controller".into(),
        body: body(),
        old_key_proof: proof(FinalityKeyRotationRoleV1::OldKeyAuthorization),
        new_key_proof: proof(FinalityKeyRotationRoleV1::NewKeyPossession),
    };
    let json = serde_json::to_string(&action).unwrap();
    assert!(json.starts_with(
        "{\"type\":\"RotateGovernanceValidatorFinalityKeyV1\",\"data\":{\"controller_account_id\":"
    ));
    let value: serde_json::Value = serde_json::from_str(&json).unwrap();
    let data = value["data"].as_object().unwrap();
    assert_eq!(data.len(), 4);
    for field in [
        "controller_account_id",
        "body",
        "old_key_proof",
        "new_key_proof",
    ] {
        assert!(data.contains_key(field));
    }
    let fields = [
        "\"controller_account_id\":",
        "\"body\":",
        "\"old_key_proof\":",
        "\"new_key_proof\":",
    ];
    let positions: Vec<_> = fields
        .iter()
        .map(|field| json.find(field).unwrap())
        .collect();
    assert!(positions.windows(2).all(|pair| pair[0] < pair[1]));
    assert_eq!(serde_json::from_str::<Action>(&json).unwrap(), action);
    let ordinary = serde_cbor::to_vec(&action).unwrap();
    assert_eq!(serde_cbor::from_slice::<Action>(&ordinary).unwrap(), action);
    let packed = serde_cbor::ser::to_vec_packed(&action).unwrap();
    assert_eq!(serde_cbor::from_slice::<Action>(&packed).unwrap(), action);
    let packed_value: serde_cbor::Value = serde_cbor::from_slice(&packed).unwrap();
    let serde_cbor::Value::Map(envelope) = packed_value else {
        panic!("action envelope")
    };
    assert_eq!(
        envelope.get(&serde_cbor::Value::Integer(0)),
        Some(&serde_cbor::Value::Integer(90))
    );
    let Some(serde_cbor::Value::Map(payload)) = envelope.get(&serde_cbor::Value::Integer(1)) else {
        panic!("action payload")
    };
    assert_eq!(payload.len(), 4);
    for index in 0..4 {
        assert!(payload.contains_key(&serde_cbor::Value::Integer(index)));
    }
}

#[test]
fn borrowed_outer_context_keeps_signed_body_rejection_before_context_comparison() {
    let mut value = body();
    let mut outer = value.authorization.clone();
    outer.signatures.insert("a".repeat(64), "b".repeat(128));
    value.validate_authorization(&outer).unwrap();
    value
        .authorization
        .signatures
        .insert("c".repeat(64), "d".repeat(128));
    assert_rotation_contract_err(
        value.validate_authorization(&outer),
        "value.validate_authorization(&outer)",
    );
}

fn assert_rotation_contract_err<T, E: std::fmt::Display>(result: Result<T, E>, context: &str) {
    let Err(err) = result else {
        panic!("expected finality key rotation rejection ({context}), got Ok");
    };
    assert!(
        !err.to_string().is_empty(),
        "{context}: empty error message"
    );
}
