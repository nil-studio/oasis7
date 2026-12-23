use super::super::World;
use super::{fixture, policy, request};
use crate::service_admission::{
    participant::account_key,
    participant_handover::{ControlSimulation, Preview},
    participant_policy::policy_digest,
    sign_read_request,
};
use oasis7_world_state::service_admission::participant_control::{
    ApprovalV1, ControlChangeV1, ControlOutcomeV1, ParticipantControlV1, ProductionGrantV1,
    binding_digest, proof::*,
};

#[path = "participant_control_transaction_tests.rs"]
mod transaction_tests;

#[path = "participant_retained_tests.rs"]
mod retained_tests;

#[path = "participant_control_publication_tests.rs"]
mod publication_tests;

#[path = "participant_write_tests.rs"]
mod write_tests;

const ISSUER: u8 = 71;
const OWNER: u8 = 72;
const B: u8 = 73;
const C: u8 = 74;

fn registered() -> (World, ControlIntentV1) {
    let mut world = fixture();
    let p = policy();
    world
        .install_private_participant_fixture_policy(p.clone())
        .unwrap();
    let (owner, admission) = request("account", "register");
    let key = account_key(&owner.request).unwrap();
    let receipt = world
        .apply_participant_registration(&owner, &admission, "main", 0)
        .unwrap();
    let intent = ControlIntentV1 {
        account_key: key,
        policy_digest: policy_digest(&p).unwrap(),
        binding_digest: binding_digest(&receipt).unwrap(),
        branch_id: "main".into(),
        reorg_epoch: 0,
        operation_id: "authorize".into(),
        expected_generation: 0,
        valid_from_tick: 0,
        valid_until_tick: 5,
        change: ControlChangeV1::Grant(ProductionGrantV1 {
            approval: ApprovalV1::AuthenticatedDevice,
            task_id: "smelt".into(),
            max_batches: 3,
            valid_from: 0,
            valid_until: 40,
        }),
    };
    (world, intent)
}

fn device(seed: u8) -> [u8; 32] {
    let key = sign_read_request("fixture", (), &hex::encode([seed; 32]))
        .unwrap()
        .subject_public_key;
    device_fingerprint(&hex::decode(key).unwrap().try_into().unwrap())
}

fn signed(domain: &str, intent: &ControlIntentV1, seed: u8) -> ControlProofV1 {
    ControlProofV1 {
        signer: sign_read_request(domain, intent.clone(), &hex::encode([seed; 32])).unwrap(),
        fresh_issuer_signature: None,
    }
}

fn approved(intent: &ControlIntentV1, seed: u8) -> ControlProofV1 {
    let mut proof = signed(DEVICE_ACCEPT, intent, seed);
    proof.fresh_issuer_signature =
        Some(signed(FRESH_ADMISSION, intent, ISSUER).signer.signature_hex);
    proof
}

fn takeover(intent: &ControlIntentV1, seed: u8, id: &str, generation: u64) -> ControlIntentV1 {
    ControlIntentV1 {
        operation_id: id.into(),
        expected_generation: generation,
        change: ControlChangeV1::Handover {
            grant_id: "authorize".into(),
            device: device(seed),
        },
        ..intent.clone()
    }
}

fn revoke(intent: &ControlIntentV1, generation: u64) -> ControlProofV1 {
    let removal = ControlIntentV1 {
        operation_id: "withdraw".into(),
        expected_generation: generation,
        change: ControlChangeV1::Revoke {
            grant_id: "authorize".into(),
        },
        ..intent.clone()
    };
    signed(OWNER_REVOKE, &removal, OWNER)
}

fn expected(generation: u64) -> ControlOutcomeV1 {
    ControlOutcomeV1 {
        committed_tick: 0,
        generation,
        cumulative_batches: 0,
    }
}

#[test]
fn verified_handover_and_revocation_are_detached_from_the_world() {
    let (world, intent) = registered();
    let before = world.snapshot();
    let mut trial = ControlSimulation::new(&world, &intent.account_key).unwrap();
    let grant = signed(OWNER_GRANT, &intent, OWNER);
    let b = approved(&takeover(&intent, B, "hand-B", 0), B);
    let c = approved(&takeover(&intent, C, "hand-C", 0), C);
    assert_eq!(trial.apply(&grant), Ok(Preview::Proposed(expected(0))));
    assert_eq!(trial.apply(&b), Ok(Preview::Proposed(expected(1))));
    assert_eq!(
        trial.apply(&c).unwrap_err(),
        "participant control operation, generation or tick mismatch"
    );
    assert_eq!(
        trial.apply(&revoke(&intent, 1)),
        Ok(Preview::Proposed(expected(2)))
    );
    assert_eq!(trial.apply(&b), Ok(Preview::Replayed(expected(1))));
    assert_eq!(
        trial
            .apply(&approved(&takeover(&intent, C, "hand-C", 2), C))
            .unwrap_err(),
        "participant control grant absent or revoked"
    );
    assert_eq!(world.snapshot(), before);
    assert_eq!(trial.into_candidate().unwrap().generation(), 2);
}

#[test]
fn owner_domains_are_disjoint_and_cannot_mint_independent_spending() {
    let (world, intent) = registered();
    let mut trial = ControlSimulation::new(&world, &intent.account_key).unwrap();
    for invalid in [
        signed(OWNER_GRANT, &intent, B),
        signed(OWNER_GRANT, &intent, ISSUER),
        signed(OWNER_REVOKE, &intent, OWNER),
        approved(&intent, OWNER),
    ] {
        assert_participant_proof_err(trial.apply(&invalid), "unauthorized grant was accepted");
    }
    let valid = signed(OWNER_GRANT, &intent, OWNER);
    trial.apply(&valid).unwrap();
    let withdrawal = revoke(&intent, 0);
    for invalid in [
        signed(OWNER_GRANT, &withdrawal.signer.request, OWNER),
        signed(OWNER_REVOKE, &withdrawal.signer.request, ISSUER),
    ] {
        assert_participant_proof_err(
            trial.apply(&invalid),
            "wrong signer or domain revoked a grant",
        );
    }
    let take = takeover(&intent, B, "hand-B", 0);
    trial.apply(&approved(&take, B)).unwrap();
    let spend = ControlIntentV1 {
        operation_id: "produce".into(),
        expected_generation: 1,
        change: ControlChangeV1::Consume {
            grant_id: "authorize".into(),
            device: device(B),
            task_id: "smelt".into(),
            batches: 1,
        },
        ..intent
    };
    assert_eq!(
        trial.apply(&approved(&spend, B)).unwrap_err(),
        "production requires an authorized task"
    );
    assert_eq!(trial.into_candidate().unwrap().generation(), 1);
}

#[test]
fn both_new_device_and_issuer_must_sign_the_exact_same_handover() {
    let (world, mut intent) = registered();
    let target = ApprovalV1::Single {
        device: device(B),
        handover_id: "hand-B".into(),
    };
    let ControlChangeV1::Grant(g) = &mut intent.change else {
        unreachable!()
    };
    g.approval = target;
    let mut trial = ControlSimulation::new(&world, &intent.account_key).unwrap();
    trial.apply(&signed(OWNER_GRANT, &intent, OWNER)).unwrap();
    let b = takeover(&intent, B, "hand-B", 0);
    let wrong_id = takeover(&intent, B, "other", 0);
    let wrong_target = takeover(&intent, C, "hand-B", 0);
    let mut substituted = approved(&b, B);
    substituted.fresh_issuer_signature = approved(&wrong_id, B).fresh_issuer_signature;
    let mut forged = approved(&b, B);
    forged.fresh_issuer_signature = Some(signed(FRESH_ADMISSION, &b, OWNER).signer.signature_hex);
    let mut bad_device = approved(&b, B);
    bad_device.signer.signature_hex = signed(DEVICE_ACCEPT, &wrong_id, B).signer.signature_hex;
    for invalid in [
        signed(DEVICE_ACCEPT, &b, B),
        approved(&b, C),
        approved(&wrong_id, B),
        approved(&wrong_target, C),
        substituted,
        forged,
        bad_device,
    ] {
        assert_participant_proof_err(
            trial.apply(&invalid),
            "mismatched device evidence was accepted",
        );
    }
    assert_eq!(
        trial.apply(&approved(&b, B)),
        Ok(Preview::Proposed(expected(1)))
    );
}

#[test]
fn revoke_first_prevents_an_unseen_takeover_and_a_retry_cannot_edit_the_grant() {
    let (world, mut intent) = registered();
    let mut trial = ControlSimulation::new(&world, &intent.account_key).unwrap();
    let grant = signed(OWNER_GRANT, &intent, OWNER);
    trial.apply(&grant).unwrap();
    let ControlChangeV1::Grant(g) = &mut intent.change else {
        unreachable!()
    };
    g.max_batches = 100;
    assert_eq!(
        trial
            .apply(&signed(OWNER_GRANT, &intent, OWNER))
            .unwrap_err(),
        "participant control operation conflict"
    );
    trial.apply(&revoke(&intent, 0)).unwrap();
    assert_eq!(
        trial
            .apply(&approved(&takeover(&intent, B, "accepted", 0), B))
            .unwrap_err(),
        "participant control grant absent or revoked"
    );
    assert_eq!(trial.apply(&grant), Ok(Preview::Replayed(expected(0))));
}

#[test]
fn signed_control_is_bound_to_world_branch_policy_receipt_and_time() {
    let (world, intent) = registered();
    let mut trial = ControlSimulation::new(&world, &intent.account_key).unwrap();
    for changed in [
        ControlIntentV1 {
            account_key: "another".into(),
            ..intent.clone()
        },
        ControlIntentV1 {
            binding_digest: "other".into(),
            ..intent.clone()
        },
        ControlIntentV1 {
            policy_digest: "other".into(),
            ..intent.clone()
        },
        ControlIntentV1 {
            branch_id: "alternate".into(),
            ..intent.clone()
        },
        ControlIntentV1 {
            reorg_epoch: 1,
            ..intent.clone()
        },
        ControlIntentV1 {
            valid_from_tick: 1,
            ..intent.clone()
        },
        ControlIntentV1 {
            valid_until_tick: 17,
            ..intent.clone()
        },
        ControlIntentV1 {
            valid_from_tick: u64::MAX,
            ..intent.clone()
        },
    ] {
        assert_participant_proof_err(
            trial.apply(&signed(OWNER_GRANT, &changed, OWNER)),
            "mismatched context was accepted",
        );
    }
    assert_eq!(
        trial.apply(&signed(OWNER_GRANT, &intent, OWNER)),
        Ok(Preview::Proposed(expected(0)))
    );
}

#[test]
fn stale_agent_or_policy_cannot_be_replaced_by_the_signed_envelope() {
    let (mut world, intent) = registered();
    let key = &intent.account_key;
    assert_participant_proof_err(
        ControlSimulation::new(&world, "unknown"),
        "no such registration",
    );
    let p = world
        .capability_revocation_state
        .participants
        .policy
        .as_mut()
        .unwrap();
    p.generation += 1;
    let mut trial = ControlSimulation::new(&world, key).unwrap();
    assert_eq!(
        trial
            .apply(&signed(OWNER_GRANT, &intent, OWNER))
            .unwrap_err(),
        "participant control scope mismatch"
    );
    let agent = world.capability_revocation_state.participants.bindings[key]
        .agent_id
        .clone();
    world
        .capability_revocation_state
        .agent_identities
        .get_mut(&agent)
        .unwrap()
        .generation += 1;
    assert_participant_proof_err(
        ControlSimulation::new(&world, key),
        "agent identity no longer matches",
    );
}

#[test]
fn expired_proof_can_only_identify_the_verified_original_after_a_roundtrip() {
    let (mut world, intent) = registered();
    let grant = signed(OWNER_GRANT, &intent, OWNER);
    let b = approved(&takeover(&intent, B, "hand-B", 0), B);
    let mut trial = ControlSimulation::new(&world, &intent.account_key).unwrap();
    trial.apply(&grant).unwrap();
    trial.apply(&b).unwrap();
    let bytes = serde_cbor::to_vec(&trial.into_candidate().unwrap()).unwrap();
    let row: ParticipantControlV1 = serde_cbor::from_slice(&bytes).unwrap();
    // Simulate an existing verified row for the read path only. Live restore
    // continues to reject nonempty controls until the write fences exist.
    world
        .capability_revocation_state
        .participant_controls
        .insert(intent.account_key.clone(), row);
    world.state.time = 6;
    let mut next = ControlSimulation::new(&world, &intent.account_key).unwrap();
    assert_eq!(next.apply(&b), Ok(Preview::Replayed(expected(1))));
    let mut stale = b.clone();
    stale.fresh_issuer_signature = None;
    assert_participant_proof_err(next.apply(&stale), "a replay still requires proof");
    assert_eq!(
        next.apply(&approved(&takeover(&intent, C, "hand-C", 1), C))
            .unwrap_err(),
        "participant control proof outside validity"
    );
    assert_eq!(next.into_candidate().unwrap().generation(), 1);
}

#[test]
fn disabling_new_registration_preserves_existing_admission_with_current_proofs() {
    let (mut world, mut intent) = registered();
    let p = world
        .capability_revocation_state
        .participants
        .policy
        .as_mut()
        .unwrap();
    p.enabled = false;
    intent.policy_digest = policy_digest(p).unwrap();
    let mut trial = ControlSimulation::new(&world, &intent.account_key).unwrap();
    assert_eq!(
        trial.apply(&signed(OWNER_GRANT, &intent, OWNER)),
        Ok(Preview::Proposed(expected(0)))
    );
    let b = takeover(&intent, B, "hand-B", 0);
    assert_eq!(
        trial.apply(&signed(DEVICE_ACCEPT, &b, B)).unwrap_err(),
        "fresh participant admission required"
    );
    assert_eq!(
        trial.apply(&approved(&b, B)),
        Ok(Preview::Proposed(expected(1)))
    );
    assert_eq!(
        trial.apply(&revoke(&intent, 1)),
        Ok(Preview::Proposed(expected(2)))
    );
}

#[test]
fn authorization_requires_a_known_namespace_and_complete_policy() {
    let (mut world, intent) = registered();
    let p = world
        .capability_revocation_state
        .participants
        .policy
        .as_mut()
        .unwrap();
    p.identity_namespace.instance_epoch.0 += 1;
    assert_participant_proof_err(
        ControlSimulation::new(&world, &intent.account_key),
        "old epoch has no policy history",
    );
    let p = world
        .capability_revocation_state
        .participants
        .policy
        .as_mut()
        .unwrap();
    p.identity_namespace.instance_epoch.0 -= 1;
    p.registry_complete = false;
    assert_participant_proof_err(
        ControlSimulation::new(&world, &intent.account_key),
        "unknown earlier ownership",
    );
}

#[test]
fn pre_approval_requires_an_independent_device_and_fresh_short_proof_each_time() {
    let (world, intent) = registered();
    let mut trial = ControlSimulation::new(&world, &intent.account_key).unwrap();
    trial.apply(&signed(OWNER_GRANT, &intent, OWNER)).unwrap();
    for seed in [OWNER, ISSUER] {
        let same = approved(&takeover(&intent, seed, "same", 0), seed);
        assert_eq!(
            trial.apply(&same).unwrap_err(),
            "participant control target mismatch"
        );
    }
    let b = approved(&takeover(&intent, B, "hand-B", 0), B);
    trial.apply(&b).unwrap();
    let c = takeover(&intent, C, "hand-C", 1);
    let mut swapped = approved(&c, C);
    swapped.fresh_issuer_signature = b.fresh_issuer_signature;
    assert_participant_proof_err(
        trial.apply(&swapped),
        "first admission reused for a different device",
    );
    let long = ControlIntentV1 {
        valid_until_tick: 17,
        ..c.clone()
    };
    assert_eq!(
        trial.apply(&approved(&long, C)).unwrap_err(),
        "participant control proof outside validity"
    );
    let proof = approved(&c, C);
    let bytes = serde_cbor::to_vec(&proof).unwrap();
    let decoded: ControlProofV1 = serde_cbor::from_slice(&bytes).unwrap();
    assert_eq!(trial.apply(&decoded), Ok(Preview::Proposed(expected(2))));
    assert_eq!(trial.apply(&proof), Ok(Preview::Replayed(expected(2))));
}

#[allow(dead_code)]
fn assert_participant_proof_err<T, E: std::fmt::Debug>(
    result: std::result::Result<T, E>,
    context: &str,
) {
    let Err(err) = result else {
        panic!("expected participant control proof rejection ({context}), got Ok");
    };
    assert!(
        !format!("{err:?}").is_empty(),
        "{context}: empty error debug"
    );
}
