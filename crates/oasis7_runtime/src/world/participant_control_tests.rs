use super::super::{CapabilityRevocationState, World, WorldError};
use super::{fixture, policy, request};
use crate::service_admission::participant::validate_registry;
use oasis7_world_state::service_admission::{
    participant::account_key,
    participant_control::{
        ApprovalV1, ControlChangeV1, ControlRequestV1, ParticipantControlV1, ProductionGrantV1,
    },
};

#[test]
fn participant_control_empty_table_preserves_legacy_json_and_cbor() {
    use std::collections::{BTreeMap, BTreeSet};
    // Wire fields of a legacy empty checkpoint, in their original order.
    #[derive(Default, serde::Serialize)]
    struct LegacyEmpty {
        epoch: u64,
        revoked_grant_ids: BTreeSet<String>,
        superseded_by: BTreeMap<String, String>,
        authority_records: BTreeMap<String, ()>,
        authority_finality_proofs: BTreeMap<String, ()>,
        finalized_receipt_id: Option<String>,
        agent_identities: BTreeMap<String, ()>,
        system_identities: BTreeMap<String, u64>,
    }
    let json = serde_json::to_vec(&LegacyEmpty::default()).unwrap();
    let cbor = serde_cbor::to_vec(&LegacyEmpty::default()).unwrap();
    let empty = CapabilityRevocationState::default();
    assert_eq!(serde_json::to_vec(&empty).unwrap(), json);
    assert_eq!(serde_cbor::to_vec(&empty).unwrap(), cbor);
    assert_eq!(
        serde_json::from_slice::<CapabilityRevocationState>(&json).unwrap(),
        empty
    );
    assert_eq!(
        serde_cbor::from_slice::<CapabilityRevocationState>(&cbor).unwrap(),
        empty
    );
}

fn registered() -> (World, String, ParticipantControlV1) {
    let mut world = fixture();
    let policy = policy();
    world
        .install_private_participant_fixture_policy(policy.clone())
        .unwrap();
    let (owner, admission) = request("account", "register");
    let key = account_key(&owner.request).unwrap();
    let receipt = world
        .apply_participant_registration(&owner, &admission, "main", 0)
        .unwrap();
    let row = ParticipantControlV1::start(
        &receipt,
        &policy,
        ControlRequestV1 {
            operation_id: "grant".into(),
            expected_generation: 0,
            evidence_digest: [1; 32],
            change: ControlChangeV1::Grant(ProductionGrantV1 {
                approval: ApprovalV1::AuthenticatedDevice,
                task_id: "smelt".into(),
                max_batches: 3,
                valid_from: 0,
                valid_until: 8,
            }),
        },
        world.state().time,
    )
    .unwrap();
    (world, key, row)
}

#[test]
fn participant_control_is_rooted_outside_policy_and_restore_stays_closed() {
    let (mut world, key, row) = registered();
    let before = world.compute_capability_authorization_root().unwrap();
    let registry = world.participant_registry_digest().unwrap();
    world
        .capability_revocation_state
        .participant_controls
        .insert(key, row);
    assert_eq!(world.participant_registry_digest().unwrap(), registry);
    world.refresh_capability_authorization_root().unwrap();
    world.verify_capability_authorization_root().unwrap();
    assert_ne!(world.capability_authorization_root(), before);
    assert!(matches!(
        World::from_snapshot(world.snapshot(), world.journal().clone()),
        Err(WorldError::CapabilityAuthorizationDenied { reason })
            if reason == "participant control enforcement not enabled"
    ));
    world
        .capability_revocation_state
        .participant_controls
        .clear();
    assert!(matches!(
        world.verify_capability_authorization_root(),
        Err(WorldError::CapabilityAuthorizationDenied { reason })
            if reason == "capability authorization root does not match durable state"
    ));
}

#[test]
fn participant_control_requires_registration_same_receipt_and_current_owner() {
    let (mut world, key, row) = registered();
    let (owner, admission) = request("second", "register-second");
    let other = account_key(&owner.request).unwrap();
    world
        .apply_participant_registration(&owner, &admission, "main", 0)
        .unwrap();

    for (target, expected) in [
        (
            "absent".to_owned(),
            "participant control without registration",
        ),
        (other, "participant control binding or history mismatch"),
    ] {
        world
            .capability_revocation_state
            .participant_controls
            .insert(target.clone(), row.clone());
        assert_eq!(validate_registry(&world).unwrap_err(), expected);
        world
            .capability_revocation_state
            .participant_controls
            .remove(&target);
    }
    let agent = world.capability_revocation_state.participants.bindings[&key]
        .agent_id
        .clone();
    world
        .capability_revocation_state
        .participant_controls
        .insert(key, row);
    assert_eq!(
        validate_registry(&world).unwrap_err(),
        "participant control enforcement not enabled"
    );
    world
        .capability_revocation_state
        .agent_identities
        .get_mut(&agent)
        .unwrap()
        .generation += 1;
    assert_eq!(
        validate_registry(&world).unwrap_err(),
        "participant control identity mismatch"
    );
}
