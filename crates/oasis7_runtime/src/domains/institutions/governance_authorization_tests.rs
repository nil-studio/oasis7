//! Execution/publication tests use synthetic parents; host tests cover qualification.
use super::*;
use crate::{GovernanceThresholdSignerPolicy, WorldEventBody};

fn world() -> World {
    let mut world = World::new();
    let key = crate::world::governance_authorization_test_support::fixture_key();
    world
        .set_governance_main_token_controller_registry(GovernanceMainTokenControllerRegistry {
            genesis_controller_account_id: "controller".into(),
            controller_signer_policies: BTreeMap::from([(
                "controller".into(),
                GovernanceThresholdSignerPolicy {
                    threshold: 1,
                    allowed_public_keys: [hex::encode(key.verifying_key().to_bytes())].into(),
                },
            )]),
            ..Default::default()
        })
        .unwrap();
    world
}
fn command() -> Action {
    Action::SubmitGovernanceValidatorAdmission {
        controller_account_id: "controller".into(),
        candidate_id: "candidate".into(),
        node_id: "node".into(),
        finality_signer_public_key: hex::encode(
            ed25519_dalek::SigningKey::from_bytes(&[9; 32])
                .verifying_key()
                .to_bytes(),
        ),
        stake: 25,
        operator_owner: "owner".into(),
        public_manifest_hash: "a".repeat(64),
    }
}

#[test]
fn new_unsigned_actions_and_raw_events_cannot_publish_governance() {
    let mut world = world();
    world.submit_action(command());
    let before = world.snapshot();
    let journal = world.journal().clone();
    assert_governance_auth_err(&world.step(), "world.step()");
    assert_eq!(world.snapshot(), before);
    assert_eq!(world.journal(), &journal);
    let event = GovernanceEvent::ValidatorAdmissionApproved {
        authorization: None,
        controller_account_id: "controller".into(),
        candidate_id: "candidate".into(),
        approved_at_epoch: 0,
    };
    assert_governance_auth_err(
        &world.append_event(WorldEventBody::Governance(event), None),
        "world.append_event(WorldEventBody::Governance(event), None)",
    );
    assert_eq!(world.snapshot(), before);
    assert_eq!(world.journal(), &journal);
}

#[test]
fn signed_event_tampering_is_rejected_before_nonce_or_registry_publication() {
    let mut world = world();
    world.submit_governance_fixture_action(command());
    let envelope = world.pending_actions().front().unwrap();
    let WorldEventBody::Governance(mut event) = world.action_to_event(envelope).unwrap() else {
        panic!("governance event");
    };
    let GovernanceEvent::ValidatorAdmissionSubmitted { stake, .. } = &mut event else {
        unreachable!()
    };
    *stake += 1;
    let before = world.snapshot();
    let journal = world.journal().clone();
    let error = world
        .append_event(WorldEventBody::Governance(event), None)
        .unwrap_err();
    assert!(format!("{error:?}").contains("signed action/effect mismatch"));
    assert_eq!(world.snapshot(), before);
    assert_eq!(world.journal(), &journal);
    assert!(world.state.governance_authorization_nonces.is_empty());
}

#[test]
fn post_prepare_failure_does_not_consume_a_valid_governance_nonce() {
    let mut world = world();
    world.submit_governance_fixture_action(command());
    let event = world
        .action_to_event(world.pending_actions().front().unwrap())
        .unwrap();
    let before = world.snapshot();
    let journal = world.journal().clone();
    world.fail_next_append_after_publication_prepare_for_test();
    assert_governance_auth_err(
        &world.append_event(event.clone(), None),
        "world.append_event(event.clone(), None)",
    );
    assert_eq!(world.snapshot(), before);
    assert_eq!(world.journal(), &journal);
    world.append_event(event, None).unwrap();
    assert_eq!(
        world
            .state
            .governance_authorization_nonces
            .get("controller"),
        Some(&1)
    );
    assert!(
        world
            .state
            .governance_validator_admissions
            .contains_key("candidate")
    );
}

#[test]
fn signed_replay_requires_its_original_qualified_parent_and_blocks_unsigned_suffix() {
    let mut original = world();
    original.submit_governance_fixture_action(command());
    let WorldEventBody::Governance(event) = original
        .action_to_event(original.pending_actions().front().unwrap())
        .unwrap()
    else {
        unreachable!()
    };
    let mut missing_parent = original.clone();
    missing_parent.formal_history_reader = None;
    missing_parent.governance_replaying = true;
    assert_governance_auth_err(
        &missing_parent.apply_governance_event(&event),
        "missing_parent.apply_governance_event(&event)",
    );
    assert!(
        missing_parent
            .state
            .governance_authorization_nonces
            .is_empty()
    );
    let mut replay = original;
    replay.governance_replaying = true;
    replay.apply_governance_event(&event).unwrap();
    assert_eq!(
        replay
            .state
            .governance_authorization_nonces
            .get("controller"),
        Some(&1)
    );
    let unsigned = GovernanceEvent::ValidatorAdmissionApproved {
        authorization: None,
        controller_account_id: "controller".into(),
        candidate_id: "candidate".into(),
        approved_at_epoch: 0,
    };
    assert_governance_auth_err(
        &replay.apply_governance_event(&unsigned),
        "replay.apply_governance_event(&unsigned)",
    );
}

fn assert_governance_auth_err<T, E: std::fmt::Debug>(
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

#[test]
fn qualified_main_token_policy_update_requires_and_verifies_governance_proof() {
    let mut world = world();
    world.initialize_empty_formal_history().unwrap();
    let id = world
        .propose_manifest_update(world.manifest().clone(), "alice")
        .unwrap();
    world.shadow_proposal(id).unwrap();
    world
        .approve_proposal(id, "bob", crate::ProposalDecision::Approve)
        .unwrap();
    let mut next = world.main_token_config().clone();
    next.inflation_policy.base_rate_bps = 500;
    world.submit_governance_fixture_action(Action::UpdateMainTokenPolicy {
        proposal_id: id,
        next,
    });
    let mut unsigned = world.pending_actions().front().unwrap().clone();
    unsigned.governance_authorization = None;
    assert!(
        world
            .validate_governance_action_authorization(&unsigned)
            .is_err()
    );
    let mut tampered = world.pending_actions().front().unwrap().clone();
    if let Action::UpdateMainTokenPolicy { next, .. } = &mut tampered.action {
        next.inflation_policy.base_rate_bps = 700;
    }
    assert!(
        world
            .validate_governance_action_authorization(&tampered)
            .is_err()
    );
    world.step_governance_fixture().unwrap();
    assert!(!world.state.main_token_scheduled_policy_updates.is_empty());
}
