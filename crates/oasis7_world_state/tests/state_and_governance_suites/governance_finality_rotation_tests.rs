//! Persistence/projection vectors only. World separately verifies authority.
#![cfg_attr(not(feature = "test_tier_full"), allow(dead_code, unused_imports))]
use crate::{GovernanceEvent, Snapshot, WorldStateProjection};
use oasis7_agent_api::world_action::GovernanceAuthorizationV1;
use oasis7_agent_api::world_action::{
    Action, FinalityKeyRotationBodyV1, FinalityKeyRotationProofV1, FinalityKeyRotationRoleV1,
    GovernanceAuthorizedActionV1,
};
use oasis7_world_state::governance::*;
use oasis7_world_state_records::governance::deserialize_finality_key_rotations;
use serde::{Deserialize, Serialize, de};
use std::collections::BTreeMap;
fn h(n: u8) -> String {
    format!("{n:02x}").repeat(32)
}
pub(crate) fn record(id: &str) -> FinalityKeyRotationRecordV1 {
    let context = GovernanceAuthorizationV1 {
        schema_version: 1,
        world_id: "rotation-vector".into(),
        chain_id: "chain".into(),
        genesis_digest: h(1),
        parent_position: 8,
        parent_record_id: h(2),
        parent_state_root: h(3),
        policy_digest: h(4),
        controller_account_id: "controller".into(),
        nonce: 1,
        valid_from_position: 9,
        valid_through_position: 9,
        signatures: BTreeMap::new(),
    };
    let body = FinalityKeyRotationBodyV1 {
        schema_version: 1,
        authorization: context.clone(),
        rotation_id: id.into(),
        candidate_id: "original-admission".into(),
        node_id: "node".into(),
        expected_generation: 1,
        old_public_key_hex: h(5),
        new_public_key_hex: h(6),
        decision_height: 9,
        activation_height: 11,
        target_epoch: 11,
    };
    let old_key_proof = FinalityKeyRotationProofV1 {
        schema_version: 1,
        role: FinalityKeyRotationRoleV1::OldKeyAuthorization,
        signature_hex: "00".repeat(64),
    };
    let new_key_proof = FinalityKeyRotationProofV1 {
        schema_version: 1,
        role: FinalityKeyRotationRoleV1::NewKeyPossession,
        signature_hex: "00".repeat(64),
    };
    let mut authorization = context;
    authorization.signatures.insert(h(7), "00".repeat(64));
    FinalityKeyRotationRecordV1 {
        authorized_action: GovernanceAuthorizedActionV1 {
            action: Box::new(Action::RotateGovernanceValidatorFinalityKeyV1 {
                controller_account_id: "controller".into(),
                body,
                old_key_proof,
                new_key_proof,
            }),
            authorization,
        },
        applied_at_tick: 9,
    }
}
fn snapshot() -> Snapshot {
    crate::codec::snapshot_from_json(include_bytes!("../../fixtures/snapshot.json")).unwrap()
}
#[derive(Deserialize)]
#[serde(transparent)]
struct History(
    #[serde(deserialize_with = "deserialize_finality_key_rotations")]
    BTreeMap<String, FinalityKeyRotationRecordV1>,
);
#[test]
fn history_rejects_declared_overflow_duplicates_wrong_ids_and_non_rotation_actions() {
    let error = serde_cbor::from_slice::<History>(&[0xb9, 0x01, 0x01])
        .err()
        .unwrap();
    assert!(error.to_string().contains("declared count"), "{error}");
    let r = record("rotation-one");
    r.validate().unwrap();
    let json = serde_json::to_string(&r).unwrap();
    assert_eq!(
        serde_json::from_str::<History>(&format!("{{\"rotation-one\":{json}}}"))
            .unwrap()
            .0
            .len(),
        1
    );
    assert_finality_rotation_err(
        &serde_json::from_str::<History>(&format!(
            "{{\"rotation-one\":{json},\"rotation-one\":{json}}}"
        )),
        "serde_json::from_str::<History>(&format!( \"{{\\\"rotation-one\\\":{j...",
    );
    assert_finality_rotation_err(
        &serde_json::from_str::<History>(&format!("{{\"different-id\":{json}}}")),
        "serde_json::from_str::<History>(&format!(\"{{\\\"different-id\\\":{js...",
    );
    let mut invalid = r.clone();
    *invalid.authorized_action.action = Action::QueryObservation {
        agent_id: "agent".into(),
    };
    assert_finality_rotation_err(&invalid.validate(), "invalid.validate()");
    let mut invalid = r.clone();
    invalid.applied_at_tick += 1;
    assert_finality_rotation_err(&invalid.validate(), "invalid.validate()");
    let invalid_json = serde_json::to_string(&invalid).unwrap();
    assert_finality_rotation_err(
        &serde_json::from_str::<History>(&format!("{{\"rotation-one\":{invalid_json}}}")),
        "serde_json::from_str::<History>(&format!(\"{{\\\"rotation-one\\\":{in...",
    );
    let mut snapshot = snapshot();
    snapshot
        .state
        .governance_finality_key_rotations
        .insert("rotation-one".into(), invalid);
    assert_finality_rotation_err(
        &crate::codec::snapshot_cbor(&snapshot),
        "crate::codec::snapshot_cbor(&snapshot)",
    );
    let mut invalid = r;
    invalid.authorized_action.authorization.nonce += 1;
    assert_finality_rotation_err(&invalid.validate(), "invalid.validate()");
}
// tier_full(slow): Multi-tick state scaling, formal proof replay, or compile-budgeted full-tier suite (>= 300 LOC)
#[cfg(feature = "test_tier_full")]
#[test]
fn rotation_map_capacity_is_enforced_in_both_decode_and_persistence() {
    let mut snapshot = snapshot();
    for i in 0..MAX_FINALITY_KEY_ROTATION_RECORDS_V1 {
        let id = format!("rotation-{i}");
        snapshot
            .state
            .governance_finality_key_rotations
            .insert(id.clone(), record(&id));
    }
    let bytes = crate::codec::snapshot_cbor(&snapshot).unwrap();
    assert_eq!(crate::codec::snapshot_from_cbor(&bytes).unwrap(), snapshot);
    snapshot
        .state
        .governance_finality_key_rotations
        .insert("one-too-many".into(), record("one-too-many"));
    assert_finality_rotation_err(
        &crate::codec::snapshot_cbor(&snapshot),
        "crate::codec::snapshot_cbor(&snapshot)",
    );
}
// tier_full(slow): Multi-tick state scaling, formal proof replay, or compile-budgeted full-tier suite (>= 300 LOC)
#[cfg(feature = "test_tier_full")]
#[test]
fn empty_history_preserves_bytes_and_atomic_projection_matches_installed_record() {
    let base = snapshot();
    let before = crate::codec::snapshot_cbor(&base).unwrap();
    assert!(
        !crate::codec::snapshot_json(&base)
            .unwrap()
            .windows(b"governance_finality_key_rotations".len())
            .any(|w| w == b"governance_finality_key_rotations")
    );
    let mut explicit_empty = base.clone();
    explicit_empty
        .state
        .governance_finality_key_rotations
        .clear();
    assert_eq!(
        crate::codec::snapshot_cbor(&explicit_empty).unwrap(),
        before
    );
    let original = record("rotation-one");
    let prepared = crate::world::governance_registry_publication::PreparedGovernanceRegistryEvent {
        event: GovernanceEvent::ValidatorFinalityKeyRotated {
            authorization: original.authorized_action.clone(),
        },
        controller_registry: base.state.governance_main_token_controller_registry.clone(),
        admissions: base.state.governance_validator_admissions.clone(),
        rotations: BTreeMap::from([("rotation-one".into(), original.clone())]),
        bootstrap_rotations: BTreeMap::new(),
        authorization_nonces: base.state.governance_authorization_nonces.clone(),
        identity_bindings: base.state.node_identity_bindings.clone(),
        account_bindings: base.state.node_main_token_account_bindings.clone(),
    };
    let projected = serde_json::to_value(
        WorldStateProjection::borrowed(&base.state).with_governance_registry_overlay(&prepared),
    )
    .unwrap();
    let mut installed = base.clone();
    prepared.install(&mut installed.state);
    assert_eq!(
        serde_json::to_value(WorldStateProjection::borrowed(&installed.state)).unwrap(),
        projected
    );
    assert_ne!(
        serde_json::to_value(WorldStateProjection::borrowed(&base.state)).unwrap(),
        projected
    );
    assert_eq!(
        installed.state.node_identity_bindings,
        base.state.node_identity_bindings
    );
    assert_eq!(
        installed.state.node_main_token_account_bindings,
        base.state.node_main_token_account_bindings
    );
    assert_eq!(
        installed.state.governance_validator_admissions,
        base.state.governance_validator_admissions
    );
    assert_eq!(
        installed.state.governance_finality_key_rotations["rotation-one"],
        original
    );
    assert_ne!(crate::codec::snapshot_cbor(&installed).unwrap(), before);
    let manifest_hash = h(20);
    let policy_hash = h(21);
    let root = |state: &crate::WorldState| {
        crate::codec::state_root_hash(&crate::codec::StateRootProjection {
            state: &WorldStateProjection::borrowed(state),
            manifest_hash: &manifest_hash,
            policy_hash: &policy_hash,
        })
        .unwrap()
    };
    assert_ne!(
        root(&installed.state),
        root(&base.state),
        "formal state-root commitments include nonempty rotation history"
    );
}
// Model the exact failure mode of an older serde reader: it ignores the new
// field and otherwise decodes a complete Snapshot. The formal delta consumer
// must reject that lossy result instead of accepting successful Deserialize.
#[derive(Serialize)]
#[serde(transparent)]
struct LossyLegacySnapshot(Snapshot);
impl<'de> Deserialize<'de> for LossyLegacySnapshot {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut value = serde_cbor::Value::deserialize(d)?;
        let serde_cbor::Value::Map(fields) = &mut value else {
            return Err(de::Error::custom("legacy snapshot map missing"));
        };
        let Some(serde_cbor::Value::Map(state)) =
            fields.get_mut(&serde_cbor::Value::Text("state".into()))
        else {
            return Err(de::Error::custom("legacy state missing"));
        };
        state.remove(&serde_cbor::Value::Text(
            "governance_finality_key_rotations".into(),
        ));
        serde_cbor::value::from_value(value)
            .map(Self)
            .map_err(de::Error::custom)
    }
}
// tier_full(slow): Multi-tick state scaling, formal proof replay, or compile-budgeted full-tier suite (>= 300 LOC)
#[cfg(feature = "test_tier_full")]
#[test]
fn formal_snapshot_and_delta_keep_nonempty_history_and_reject_lossy_legacy_decode() {
    let base = snapshot();
    let mut rotated = base.clone();
    rotated
        .state
        .governance_finality_key_rotations
        .insert("rotation-one".into(), record("rotation-one"));
    let bytes = crate::codec::snapshot_cbor(&rotated).unwrap();
    let reference = blake3::hash(&bytes).to_hex().to_string();
    assert_eq!(
        crate::resolve_snapshot_artifact(&reference, &|_| Ok(bytes.clone())).unwrap(),
        rotated
    );
    let delta = crate::SnapshotDeltaV1::between(&base, &rotated).unwrap();
    assert_eq!(delta.apply(&base).unwrap(), rotated);
    let error = delta.apply(&LossyLegacySnapshot(base)).err().unwrap();
    assert!(error.contains("typed canonical output mismatch"), "{error}");
    let event = GovernanceEvent::ValidatorFinalityKeyRotated {
        authorization: record("rotation-one").authorized_action,
    };
    let encoded = serde_json::to_vec(&event).unwrap();
    assert_eq!(
        serde_json::from_slice::<GovernanceEvent>(&encoded).unwrap(),
        event
    );
    assert_finality_rotation_err(
        &serde_json::from_value::<GovernanceEvent>(
            serde_json::json!({"ValidatorFinalityKeyRotated":{}}),
        ),
        "serde_json::from_value::<GovernanceEvent>( serde_json::json!({\"Valid...",
    );
}

// tier_full(slow): Multi-tick state scaling, formal proof replay, or compile-budgeted full-tier suite (>= 300 LOC)
#[cfg(feature = "test_tier_full")]
#[test]
fn world_rotation_manual_codec_roundtrips_and_bounds_history() {
    let mut state = crate::WorldState::default();
    state
        .governance_finality_key_rotations
        .insert("rotation-one".into(), record("rotation-one"));
    let json = serde_json::to_vec(&state).unwrap();
    let decoded: crate::WorldState = serde_json::from_slice(&json).unwrap();
    assert_eq!(
        decoded.governance_finality_key_rotations,
        state.governance_finality_key_rotations
    );
    {
        let bytes = serde_cbor::to_vec(&state).unwrap();
        let decoded: crate::WorldState = serde_cbor::from_slice(&bytes).unwrap();
        assert_eq!(
            decoded.governance_finality_key_rotations,
            state.governance_finality_key_rotations
        );
    }
    // Whole-WorldState packed serialization predates this extension and is
    // not its legacy deserialize contract: packed field 0 is time, whereas
    // the legacy decoder's field 0 is optional WorldRules. Keep rejection.
    let legacy_packed = serde_cbor::ser::to_vec_packed(&crate::WorldState::default()).unwrap();
    let legacy_error = serde_cbor::from_slice::<crate::WorldState>(&legacy_packed).unwrap_err();
    assert!(
        legacy_error
            .to_string()
            .contains("expected struct WorldRulesStateV1")
    );
    let packed = serde_cbor::ser::to_vec_packed(&state).unwrap();
    let error = serde_cbor::from_slice::<crate::WorldState>(&packed).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("expected struct WorldRulesStateV1"),
        "{error}"
    );
    let original = record("rotation-one");
    let packed_record = serde_cbor::ser::to_vec_packed(&original).unwrap();
    assert_eq!(
        serde_cbor::from_slice::<FinalityKeyRotationRecordV1>(&packed_record).unwrap(),
        original
    );
    // A declared 257-entry map is rejected before records can be allocated.
    let field = b"governance_finality_key_rotations";
    let mut overflow = vec![0xa1, 0x78, field.len() as u8];
    overflow.extend_from_slice(field);
    overflow.extend_from_slice(&[0xb9, 0x01, 0x01]);
    let error = serde_cbor::from_slice::<crate::WorldState>(&overflow).unwrap_err();
    assert!(error.to_string().contains("declared count"), "{error}");
}

fn assert_finality_rotation_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
